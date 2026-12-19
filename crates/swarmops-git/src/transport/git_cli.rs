//! The [`Transport`] trait, the types it speaks in, and [`GitCli`], its one implementation:
//! the user's own git, spawned against the mirror.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{Read, Write as _};
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread;

use base64::Engine as _;
use swarmops_process::{Command, ExitStatus, Stdio};

use super::classify;
use crate::oid::GitOid;

/// What moves bytes between the mirror and a remote. [`GitCli`] is the one implementation;
/// a native transport would be a second, and its callers would not change.
pub trait Transport {
    /// The branch the remote's `HEAD` names, by its short name (`git ls-remote --symref <url>
    /// HEAD`); `None` when the remote names none (an empty repository, or a server that does not
    /// advertise an unborn `HEAD`).
    fn ls_remote_head(
        &self,
        url: &RemoteUrl,
        cred: &Credential,
    ) -> Result<Option<String>, TransportError>;

    /// Fetches `refspecs` from the remote at `url` into the bare repository `mirror`.
    fn fetch(
        &self,
        mirror: &Path,
        url: &RemoteUrl,
        cred: &Credential,
        refspecs: &[RefSpec],
    ) -> Result<(), TransportError>;

    /// Sends `update` from `mirror` to the remote at `url`, by compare-and-swap: the remote
    /// branch moves only from `update.expect` (absent when `None`), and never by force.
    fn push(
        &self,
        mirror: &Path,
        url: &RemoteUrl,
        cred: &Credential,
        update: &PushUpdate,
    ) -> Result<PushOutcome, TransportError>;

    /// The objects `new` reaches that `old` does not, in `mirror`: each blob with its size and
    /// path, and their bytes on disk together (`git rev-list --objects --disk-usage`).
    fn new_objects(
        &self,
        mirror: &Path,
        new: GitOid,
        old: Option<GitOid>,
    ) -> Result<NewObjects, TransportError>;

    /// Runs git's own automatic housekeeping on `mirror`, in the foreground (`git gc --auto`).
    fn gc_auto(&self, mirror: &Path) -> Result<(), TransportError>;

    /// Whether `ancestor` is `descendant` or one of its ancestors, in `mirror`.
    fn is_ancestor(
        &self,
        mirror: &Path,
        ancestor: GitOid,
        descendant: GitOid,
    ) -> Result<bool, TransportError>;

    /// Whether `mirror` holds every object `tips` reach, short of what its refs outside
    /// `refs/incoming/` reach already: a fetch's received objects are all there before any
    /// tracking ref moves to them. A missing object, or a commit or tree it cannot parse where it
    /// walks, is [`RejectReason::BadObjects`]. No object is checked against its id: a damaged
    /// blob passes, as does a tip whose file holds another object's bytes, and the import after
    /// the check refuses them (it checks each object it reads against its id, and that a tip is a
    /// commit).
    ///
    /// A transport that does not check refuses: the default body fails closed.
    fn closed(&self, mirror: &Path, tips: &[GitOid]) -> Result<(), TransportError> {
        let _ = (mirror, tips);
        Err(TransportError::Rejected {
            reason: RejectReason::BadObjects,
            refs: Vec::new(),
            remote_messages: vec!["closure check not implemented by this transport".to_owned()],
            git_exit: None,
            stderr_tail: String::new(),
            token_env_unset: false,
            login_used: false,
        })
    }
}

/// The user's git, as a [`Transport`].
#[derive(Clone)]
#[non_exhaustive]
pub struct GitCli {
    /// The binary: `SWARMOPS_GIT`, else `git` as `PATH` finds it.
    binary: PathBuf,
    /// The caller's environment, which each child inherits but for what the rules drop.
    env: Vec<(OsString, OsString)>,
}

impl GitCli {
    /// Locates the binary; fails only with [`TransportError::GitMissing`]. Its version is read
    /// by the first command it runs, so a push that sends nothing runs no git.
    pub fn find() -> Result<GitCli, TransportError> {
        GitCli::find_with_env(std::env::vars_os())
    }

    /// [`GitCli::find`] in the environment `env` instead of the process's: the binary is
    /// looked up in it, the children inherit it, and a remote's token variable is read from it.
    /// A stored token is never read from it: [`Credential::stored`] carries that one.
    pub fn find_with_env<I>(env: I) -> Result<GitCli, TransportError>
    where
        I: IntoIterator<Item = (OsString, OsString)>,
    {
        let env: Vec<(OsString, OsString)> = env.into_iter().collect();
        let binary = locate(&env).ok_or(TransportError::GitMissing)?;
        Ok(GitCli { binary, env })
    }

    /// The binary this runs.
    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// The caller's value of `key`, if set.
    fn var(&self, key: &str) -> Option<&OsStr> {
        lookup(&self.env, key)
    }

    /// The one place every child is built: the version checked (once per process and binary),
    /// the environment cleaned and set, the configuration passed in it, stdin closed. `args`
    /// already end in `--end-of-options` and the values, where values follow.
    fn command(&self, call: &Call<'_>, args: &[OsString]) -> Result<Child, TransportError> {
        self.check_version()?;
        let mut command = self.base_command();
        command.args(args);

        // 1. The mirror: git's repository, and hooks from an empty directory. Its path, given
        //    and canonical, is redacted like a token: git names it in errors (a held ref lock).
        let mut secrets = Secrets::default();
        let mut config: Vec<(String, OsString)> = CONFIG
            .iter()
            .map(|(key, value)| ((*key).to_owned(), OsString::from(value)))
            .collect();
        if let Some(mirror) = call.mirror {
            command.env("GIT_DIR", mirror).current_dir(mirror);
            config.push(("core.hooksPath".to_owned(), mirror.join(HOOKS_NONE).into()));
            secrets.add(mirror.to_string_lossy().into_owned());
            if let Ok(canonical) = mirror.canonicalize() {
                secrets.add(canonical.to_string_lossy().into_owned());
            }
        }

        // 2. The transports git may use: the remote's scheme alone, or none.
        let allowed = call.remote.map_or("", |(url, _)| url.protocol.as_str());
        command.env("GIT_ALLOW_PROTOCOL", allowed);

        // 3. The remote's token, the variable's or the stored one, as a header keyed by its URL.
        //    git keeps that header for the whole command: after it follows a redirect of its
        //    first request, it adds the header itself to what it sends the new address. A call
        //    with a token therefore follows no redirect, and fails at one. The token's three
        //    forms are redacted whichever it is.
        let remote_token = call
            .remote
            .and_then(|(url, cred)| Some((url, self.token(url, cred)?)));
        if let Some((url, token)) = remote_token {
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{TOKEN_USER}:{token}"));
            let header = format!("Authorization: Basic {encoded}");
            let key = format!("http.{}.extraHeader", url.as_str());
            config.push((key, header.clone().into()));
            config.push((FOLLOW_REDIRECTS.to_owned(), "false".into()));
            secrets.add(header);
            secrets.add(encoded);
            secrets.add(token);
        }

        // 4. The configuration, in the environment (never in the arguments, which others see).
        command.env("GIT_CONFIG_COUNT", config.len().to_string());
        for (n, (key, value)) in config.into_iter().enumerate() {
            command
                .env(format!("GIT_CONFIG_KEY_{n}"), key)
                .env(format!("GIT_CONFIG_VALUE_{n}"), value);
        }
        Ok(Child { command, secrets })
    }

    /// git with the cleaned environment, stdin closed, and nothing of a call's own. Native sync
    /// reads its environment for the ssh it spawns, so that both wires give ssh the same one.
    pub fn base_command(&self) -> Command {
        let mut command = Command::new(&self.binary);
        command
            .env_clear()
            .envs(self.env.iter().filter(|(key, _)| kept(key)).cloned())
            .envs(FIXED_ENV)
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::null());
        command
    }

    /// git for `swarmops serve` (M14), on the serving repository `git_dir`: [`base_command`]'s
    /// cleaned environment, without the caller's [`SERVE_DROPPED_VARS`] either; `GIT_DIR` and
    /// the working directory `git_dir`; no transport (`GIT_ALLOW_PROTOCOL` empty); and the
    /// configuration in the environment, [`CONFIG`] then `config`, which wins. The caller adds
    /// the service and its arguments, and the stdio it serves on (stdin is closed here).
    ///
    /// The version is checked first, as for every other child (once per process and binary):
    /// [`TransportError::GitMissing`] or [`TransportError::GitTooOld`], and no command.
    ///
    /// [`base_command`]: GitCli::base_command
    pub(crate) fn serve_command(
        &self,
        git_dir: &Path,
        config: &[(&str, &OsStr)],
    ) -> Result<Command, TransportError> {
        self.check_version()?;
        let mut command = self.base_command();
        for key in SERVE_DROPPED_VARS {
            command.env_remove(key);
        }
        command
            .env("GIT_DIR", git_dir)
            .current_dir(git_dir)
            .env("GIT_ALLOW_PROTOCOL", "");

        // The configuration, in the environment (never in the arguments, which others see).
        let fixed = CONFIG.iter().map(|(key, value)| (*key, OsStr::new(value)));
        let entries: Vec<(&str, &OsStr)> = fixed.chain(config.iter().copied()).collect();
        command.env("GIT_CONFIG_COUNT", entries.len().to_string());
        for (n, (key, value)) in entries.into_iter().enumerate() {
            command
                .env(format!("GIT_CONFIG_KEY_{n}"), key)
                .env(format!("GIT_CONFIG_VALUE_{n}"), value);
        }
        Ok(command)
    }

    /// Whether `ancestor` is `descendant` or one of its ancestors in the bare repository
    /// `git_dir`, with the objects of a push git holds in `quarantine` seen first: its
    /// `pre-receive` hook's view (`GIT_OBJECT_DIRECTORY` the quarantine, `git_dir`'s objects
    /// its alternate). [`Transport::is_ancestor`] clears both variables, so it sees no
    /// quarantined commit (git 2.43.0 exits 128 on one).
    pub fn quarantine_is_ancestor(
        &self,
        git_dir: &Path,
        quarantine: &Path,
        ancestor: GitOid,
        descendant: GitOid,
    ) -> Result<bool, TransportError> {
        let call = Call {
            mirror: Some(git_dir),
            remote: None,
        };
        let args = args(
            &["merge-base", "--is-ancestor", END_OF_OPTIONS],
            [ancestor, descendant].map(|oid| OsString::from(oid.to_string())),
        );
        let objects = git_dir.join(OBJECTS);
        let env = [
            (OBJECT_DIRECTORY, quarantine.as_os_str()),
            (ALTERNATE_OBJECT_DIRECTORIES, objects.as_os_str()),
        ];

        // Exit 0: an ancestor; 1: not one; anything else: git failed.
        let ran = self.spawn_env(&call, &args, &Input::Null, &env)?;
        match ran.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(self.failure(&call, &ran)),
        }
    }

    /// Fetches the objects `tip` reaches from the repository `source` into the bare repository
    /// `git_dir`, checked by git's fsck, over protocol v2; no ref is written, and nothing but the
    /// local `file` transport is allowed. `serve --prepare`'s seed (the M17 serve-load design,
    /// preparation).
    pub fn fetch_objects(
        &self,
        git_dir: &Path,
        source: &Path,
        tip: GitOid,
    ) -> Result<(), TransportError> {
        let call = Call {
            mirror: Some(git_dir),
            remote: None,
        };
        let values = [
            source.as_os_str().to_owned(),
            OsString::from(tip.to_string()),
        ];
        let args = args(&SEED_FLAGS, values);
        let env = [(ALLOW_PROTOCOL, OsStr::new(FILE_PROTOCOL))];
        let ran = self.spawn_env(&call, &args, &Input::Null, &env)?;
        if ran.status.success() {
            return Ok(());
        }
        Err(self.failure(&call, &ran))
    }

    /// Packs every object of the bare repository `git_dir` into one pack with a reachability
    /// bitmap, the loose ones and the older packs removed (`git repack -a -d -b`).
    pub fn repack_full(&self, git_dir: &Path) -> Result<(), TransportError> {
        let call = Call {
            mirror: Some(git_dir),
            remote: None,
        };
        let args = args(&["repack", "-a", "-d", "-b", "-q"], []);
        self.git(&call, &args, &Input::Null)?;
        Ok(())
    }

    /// Adds a layer of git's commit-graph for the commits the refs of the bare repository
    /// `git_dir` reach (`git commit-graph write --reachable --split`).
    pub fn write_commit_graph(&self, git_dir: &Path) -> Result<(), TransportError> {
        let call = Call {
            mirror: Some(git_dir),
            remote: None,
        };
        let args = args(&["commit-graph", "write", "--reachable", "--split"], []);
        self.git(&call, &args, &Input::Null)?;
        Ok(())
    }

    /// The token a call on `url` sends for `cred`. A variable `cred` names decides alone: its
    /// token, or none when it holds none (the stored token is not a fallback, so that a remote
    /// that names a variable never sends another credential). With no variable named, the
    /// stored token, by [`stored`]'s rule. `None` leaves the credential to git's own helpers.
    fn token(&self, url: &RemoteUrl, cred: &Credential) -> Option<String> {
        if cred.token_env.is_some() {
            return self.env_token(cred);
        }
        stored(url, cred).map(str::to_owned)
    }

    /// The token in the variable `cred` names, when it is set, not empty and UTF-8.
    fn env_token(&self, cred: &Credential) -> Option<String> {
        let name = cred.token_env.as_deref()?;
        let value = self.var(name)?.to_str()?;
        (!value.is_empty()).then(|| value.to_owned())
    }

    /// Whether `cred` names a token variable that holds no token.
    fn token_env_unset(&self, cred: &Credential) -> bool {
        cred.token_env.is_some() && self.env_token(cred).is_none()
    }

    /// Refuses a git older than [`MIN_GIT`], by `git version`, read once per process for each
    /// binary.
    fn check_version(&self) -> Result<(), TransportError> {
        static CHECKED: Mutex<BTreeMap<PathBuf, Result<(), TransportError>>> =
            Mutex::new(BTreeMap::new());
        let mut checked = CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = checked.get(&self.binary) {
            return known.clone();
        }
        let found = self.read_version();
        checked.insert(self.binary.clone(), found.clone());
        found
    }

    /// `git version`, against [`MIN_GIT`].
    fn read_version(&self) -> Result<(), TransportError> {
        let mut command = self.base_command();
        command.arg("version");
        let ran = run(&mut command, &Input::Null)?;
        if !ran.status.success() {
            return Err(TransportError::GitMissing);
        }

        // `git version 2.43.0`, or `git version 2.39.3 (Apple Git-146)`.
        let line = String::from_utf8_lossy(&ran.stdout);
        let found = line
            .trim()
            .strip_prefix("git version ")
            .unwrap_or(line.trim())
            .to_owned();
        match release(&found) {
            Some(release) if release >= MIN_GIT => Ok(()),
            _ => Err(TransportError::GitTooOld { found }),
        }
    }

    /// Runs `args` for `call` with `input` on stdin; a non-zero exit is classified.
    fn git(
        &self,
        call: &Call<'_>,
        args: &[OsString],
        input: &Input,
    ) -> Result<Ran, TransportError> {
        let ran = self.spawn(call, args, input)?;
        if ran.status.success() {
            return Ok(ran);
        }
        Err(self.failure(call, &ran))
    }

    /// Runs `args` for `call` with `input` on stdin, whatever its exit; its output redacted.
    fn spawn(
        &self,
        call: &Call<'_>,
        args: &[OsString],
        input: &Input,
    ) -> Result<Ran, TransportError> {
        self.spawn_env(call, args, input, &[])
    }

    /// [`GitCli::spawn`], with `env` set after the cleaned environment.
    fn spawn_env(
        &self,
        call: &Call<'_>,
        args: &[OsString],
        input: &Input,
        env: &[(&str, &OsStr)],
    ) -> Result<Ran, TransportError> {
        let Child {
            mut command,
            secrets,
        } = self.command(call, args)?;
        command.envs(env.iter().copied());
        let mut ran = run(&mut command, input)?;
        ran.stderr = secrets.redact(&ran.stderr);
        ran.porcelain = secrets.redact(&String::from_utf8_lossy(&ran.stdout));
        Ok(ran)
    }

    /// What git's failure in `ran` was, for `call`.
    fn failure(&self, call: &Call<'_>, ran: &Ran) -> TransportError {
        classify::failure(&self.said(call, ran))
    }

    /// What git said in `ran`, for the classifier.
    fn said<'a>(&self, call: &Call<'_>, ran: &'a Ran) -> classify::Said<'a> {
        classify::Said {
            exit: ran.status.code(),
            stderr: &ran.stderr,
            token_env_unset: call
                .remote
                .is_some_and(|(_, cred)| self.token_env_unset(cred)),
            login_used: call
                .remote
                .is_some_and(|(url, cred)| stored(url, cred).is_some()),
        }
    }
}

impl fmt::Debug for GitCli {
    // The environment may hold tokens: only the binary is shown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitCli")
            .field("binary", &self.binary)
            .finish_non_exhaustive()
    }
}

impl Transport for GitCli {
    fn ls_remote_head(
        &self,
        url: &RemoteUrl,
        cred: &Credential,
    ) -> Result<Option<String>, TransportError> {
        let call = Call {
            mirror: None,
            remote: Some((url, cred)),
        };
        let args = args(
            &["ls-remote", "--symref", END_OF_OPTIONS],
            [OsString::from(url.as_str()), OsString::from("HEAD")],
        );
        let ran = self.git(&call, &args, &Input::Null)?;

        // `ref: refs/heads/main<TAB>HEAD`: the symbolic ref, when the remote names one.
        let head = ran.porcelain.lines().find_map(|line| {
            let target = line.strip_prefix("ref: ")?.strip_suffix("\tHEAD")?;
            target.strip_prefix(HEADS).map(str::to_owned)
        });
        Ok(head)
    }

    fn fetch(
        &self,
        mirror: &Path,
        url: &RemoteUrl,
        cred: &Credential,
        refspecs: &[RefSpec],
    ) -> Result<(), TransportError> {
        let call = Call {
            mirror: Some(mirror),
            remote: Some((url, cred)),
        };

        // The mirror records what the remote holds: each refspec forced (`+`).
        let values = std::iter::once(OsString::from(url.as_str())).chain(
            refspecs
                .iter()
                .map(|spec| OsString::from(format!("+{}:{}", spec.src, spec.dst))),
        );
        let args = args(&FETCH_FLAGS, values);
        self.git(&call, &args, &Input::Null)?;
        Ok(())
    }

    fn push(
        &self,
        mirror: &Path,
        url: &RemoteUrl,
        cred: &Credential,
        update: &PushUpdate,
    ) -> Result<PushOutcome, TransportError> {
        let call = Call {
            mirror: Some(mirror),
            remote: Some((url, cred)),
        };

        // 1. The lease (the branch's expected commit, empty: absent) and one refspec, never `+`.
        let dst = format!("{HEADS}{}", update.branch);
        let expect = update
            .expect
            .map_or_else(String::new, |oid| oid.to_string());
        let mut argv: Vec<OsString> = PUSH_FLAGS.iter().map(OsString::from).collect();
        argv.extend([
            OsString::from(format!("--force-with-lease={dst}:{expect}")),
            OsString::from(END_OF_OPTIONS),
            OsString::from(url.as_str()),
            OsString::from(format!("{}:{dst}", update.new)),
        ]);

        // 2. The outcome, from the porcelain line of the branch.
        let ran = self.spawn(&call, &argv, &Input::Null)?;
        let said = self.said(&call, &ran);
        classify::pushed(&ran.porcelain, &dst, &update.branch, &said)
    }

    fn new_objects(
        &self,
        mirror: &Path,
        new: GitOid,
        old: Option<GitOid>,
    ) -> Result<NewObjects, TransportError> {
        let call = Call {
            mirror: Some(mirror),
            remote: None,
        };
        let range: Vec<OsString> = std::iter::once(new.to_string())
            .chain(old.map(|old| format!("^{old}")))
            .map(OsString::from)
            .collect();

        // 1. The objects `new` adds, each tree and blob with a path.
        let listed = self.git(
            &call,
            &args(&["rev-list", "--objects", END_OF_OPTIONS], range.clone()),
            &Input::Null,
        )?;
        let named: BTreeMap<GitOid, String> = listed
            .porcelain
            .lines()
            .filter_map(|line| {
                let (hex, path) = line.split_once(' ')?;
                Some((GitOid::from_hex(hex.as_bytes())?, path.to_owned()))
            })
            .collect();

        // 2. Their types and sizes: cat-file reads the ids on a pipe, one 40-hex line each.
        let mut blobs = Vec::new();
        if !named.is_empty() {
            let lines = named.keys().map(GitOid::to_string).collect();
            let sized = self.git(
                &call,
                &args(&["cat-file", "--batch-check"], []),
                &Input::Lines(lines),
            )?;
            blobs = sized
                .porcelain
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split(' ');
                    let id = GitOid::from_hex(fields.next()?.as_bytes())?;
                    let size = match fields.next()? {
                        "blob" => fields.next()?.parse().ok()?,
                        _ => return None,
                    };
                    Some((id, size, named.get(&id)?.clone()))
                })
                .collect();
        }

        // 3. Their bytes on disk together.
        let usage = self.git(
            &call,
            &args(
                &["rev-list", "--objects", "--disk-usage", END_OF_OPTIONS],
                range,
            ),
            &Input::Null,
        )?;
        let disk_usage = usage.porcelain.trim().parse().unwrap_or(0);
        Ok(NewObjects { blobs, disk_usage })
    }

    fn gc_auto(&self, mirror: &Path) -> Result<(), TransportError> {
        let call = Call {
            mirror: Some(mirror),
            remote: None,
        };
        self.git(&call, &args(&["gc", "--auto", "--quiet"], []), &Input::Null)?;
        Ok(())
    }

    fn is_ancestor(
        &self,
        mirror: &Path,
        ancestor: GitOid,
        descendant: GitOid,
    ) -> Result<bool, TransportError> {
        let call = Call {
            mirror: Some(mirror),
            remote: None,
        };
        let args = args(
            &["merge-base", "--is-ancestor", END_OF_OPTIONS],
            [ancestor, descendant].map(|oid| OsString::from(oid.to_string())),
        );

        // Exit 0: an ancestor; 1: not one; anything else: git failed.
        let ran = self.spawn(&call, &args, &Input::Null)?;
        match ran.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(self.failure(&call, &ran)),
        }
    }

    fn closed(&self, mirror: &Path, tips: &[GitOid]) -> Result<(), TransportError> {
        let call = Call {
            mirror: Some(mirror),
            remote: None,
        };

        // The tips on stdin, positive; then every ref outside the incoming namespace, negative.
        let lines = tips.iter().map(GitOid::to_string).collect();
        let ran = self.spawn(&call, &args(&CLOSED_FLAGS, []), &Input::Lines(lines))?;
        if ran.status.success() {
            return Ok(());
        }
        Err(classify::closure(&self.said(&call, &ran)))
    }
}

/// A remote's URL that the rules accept: `https://`, `ssh://` or the scp form, and plain
/// `http://` to a loopback address only.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RemoteUrl {
    /// The URL, as given.
    url: String,
    /// The host it names, without user, port or brackets.
    host: String,
    /// The transport git uses for it.
    protocol: Protocol,
}

impl RemoteUrl {
    /// `url`, checked against the rules.
    pub fn parse(url: &str) -> Result<RemoteUrl, UrlRefused> {
        // 1. Nothing git could read as an option, and no control character.
        if url.starts_with('-') {
            return Err(UrlRefused::OptionLike);
        }
        if url.chars().any(char::is_control) {
            return Err(UrlRefused::Scheme);
        }

        // 2. `<scheme>://…`, or the scp form `[user@]host:path`.
        let (protocol, user, host) = if let Some((scheme, rest)) = url.split_once("://") {
            let protocol = Protocol::of(scheme).ok_or(UrlRefused::Scheme)?;
            let authority = rest.split('/').next().unwrap_or_default();
            let (user, host_port) = split_user(authority);
            (protocol, user, host_of(host_port))
        } else {
            let (user, host) = scp_parts(url).ok_or(UrlRefused::Scheme)?;
            (Protocol::Ssh, user, host)
        };

        // 3. The user and host: neither an option, no password, a host at all.
        if user.is_some_and(|user| user.starts_with('-')) || host.starts_with('-') {
            return Err(UrlRefused::OptionLike);
        }
        if user.is_some_and(|user| user.contains(':')) {
            return Err(UrlRefused::CredentialInUrl);
        }

        // Any user of an HTTP(S) URL may be a token, and no shape tells one from a name: none
        // is taken (`https://ghp@host` is refused as `https://user@host` is). ssh never takes
        // a token there.
        let web = matches!(protocol, Protocol::Https | Protocol::Http);
        if web && user.is_some() {
            return Err(UrlRefused::CredentialInUrl);
        }
        if host.is_empty() {
            return Err(UrlRefused::Scheme);
        }

        // 4. Plain HTTP to a literal loopback address only.
        if protocol == Protocol::Http && !is_loopback(host) {
            return Err(UrlRefused::CleartextHttp);
        }
        Ok(RemoteUrl {
            url: url.to_owned(),
            host: host.to_owned(),
            protocol,
        })
    }

    /// The host the URL names, without user or port.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The URL, as given.
    pub fn as_str(&self) -> &str {
        &self.url
    }

    /// The host a stored login is looked up by: the [`host_key`] of the URL's authority, which
    /// is what git names to a credential helper as `host=`, lower-cased and without the
    /// scheme's own port. `None` for an ssh URL (`ssh://` or the scp form), which takes no
    /// token, and for an authority [`host_key`] refuses: such a remote gets no stored token.
    pub fn credential_host(&self) -> Option<String> {
        let https = match self.protocol {
            Protocol::Https => true,
            Protocol::Http => false,
            Protocol::Ssh => return None,
        };

        // The authority again, from the URL: `host` has lost the port.
        let (_scheme, rest) = self.url.split_once("://")?;
        host_key(rest.split('/').next().unwrap_or_default(), https)
    }
}

/// The key a login is stored and looked up by, for the authority `authority` of an `https://`
/// URL (`https` true) or an `http://` one: `host` or `host:port`, lower-cased, without the
/// scheme's own port (443 for https, 80 for http), so that `https://host` and `https://host:443`
/// share a key and `http://host:443` does not share theirs.
///
/// `None` for anything but a name of 1 to 253 of `a-z`, `0-9`, `.` and `-`, or a bracketed IPv6
/// address, each with an optional port: 1 to 5 digits, no leading zero, 1 to 65535. A user part,
/// a `?`, a `#`, a `%`, an empty port or a space is refused, never cut off: two keys are the
/// same host only when they are equal, and what has no key gets no stored token.
pub fn host_key(authority: &str, https: bool) -> Option<String> {
    let authority = authority.to_ascii_lowercase();

    // 1. The host, and the port's text when a `:` follows the host.
    let (host, port) = if authority.starts_with('[') {
        let (host, rest) = authority.split_at(authority.find(']')? + 1);
        host.trim_matches(['[', ']']).parse::<Ipv6Addr>().ok()?;
        let port = match rest {
            "" => None,
            rest => Some(rest.strip_prefix(':')?),
        };
        (host, port)
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority.as_str(), None),
        };
        let named = (1..=HOST_MAX).contains(&host.len())
            && host.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-".contains(&byte)
            });
        if !named {
            return None;
        }
        (host, port)
    };

    // 2. The port: a number as one writes it, left out when it is the scheme's own.
    let Some(port) = port else {
        return Some(host.to_owned());
    };
    let written = (1..=5).contains(&port.len())
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && !port.starts_with('0');
    if !written {
        return None;
    }
    let port: u16 = port.parse().ok()?;
    let own: u16 = if https { 443 } else { 80 };
    Some(if port == own {
        host.to_owned()
    } else {
        format!("{host}:{port}")
    })
}

/// The stored token a call on `url` sends for `cred`: the one `cred` carries, when it names no
/// token variable, the token is not empty, and `url` has a [`RemoteUrl::credential_host`]. Whose
/// host the token is for is the caller's rule: it sets [`Credential::stored`] only from the login
/// whose host equals that key.
fn stored<'a>(url: &RemoteUrl, cred: &'a Credential) -> Option<&'a str> {
    if cred.token_env.is_some() {
        return None;
    }
    url.credential_host()?;
    let token = cred.stored.as_ref()?.0.as_str();
    (!token.is_empty()).then_some(token)
}

/// Why a URL is refused (`E_INVALID_ARG`, `details.reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UrlRefused {
    /// `http://` to a host that is not a loopback address: `cleartext_http`.
    CleartextHttp,
    /// `file://`, a local path, `ext::`, `fd::` or any other scheme: `url_scheme`.
    Scheme,
    /// A URL with a password, or an HTTP(S) URL with a user part, whatever the user is:
    /// `credential_in_url`.
    CredentialInUrl,
    /// A URL or a host that starts with `-`: `url_option`.
    OptionLike,
}

/// How git authenticates to a remote. A variable `token_env` names decides alone: its token is
/// sent, or none when it holds none. With no variable named, the `stored` token is sent, to an
/// `https://` or loopback `http://` remote only. With neither, git's own credentials apply (its
/// helpers), as they do when a token is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Credential {
    /// The environment variable that holds a token, by its name; never the token.
    pub token_env: Option<String>,
    /// The token of the login kept for the remote's host ([`RemoteUrl::credential_host`]). The
    /// caller sets it from that host's login alone; it is not used when `token_env` is named.
    pub stored: Option<StoredToken>,
}

/// A token a login keeps, on its way to the one place a token becomes a header. It has no
/// `Display` and no serde form, and its `Debug` shows no part of it, so that a [`Credential`]
/// can be printed.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredToken(String);

impl StoredToken {
    /// `token`, as the login keeps it.
    pub fn new(token: String) -> StoredToken {
        StoredToken(token)
    }
}

impl fmt::Debug for StoredToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoredToken(<redacted>)")
    }
}

/// A fetch refspec: the remote's refs that `src` matches, stored in the mirror as `dst`. The
/// mirror's refs record what the remote holds, so a fetch moves them to it whatever it was
/// (`+src:dst`); a push never takes a refspec.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RefSpec {
    /// The remote's refs, such as `refs/heads/*`.
    pub src: String,
    /// Where the mirror keeps them, such as `refs/remotes/origin/*`.
    pub dst: String,
}

impl RefSpec {
    /// The refspec storing the remote's `src` refs as `dst`.
    pub fn new(src: String, dst: String) -> RefSpec {
        RefSpec { src, dst }
    }
}

/// One branch update of a push.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PushUpdate {
    /// The commit the branch is to name.
    pub new: GitOid,
    /// The remote branch, by its short name.
    pub branch: String,
    /// The commit the branch must name now; `None`: it must not exist.
    pub expect: Option<GitOid>,
}

impl PushUpdate {
    /// The update moving `branch` to `new` when it names `expect` now.
    pub fn new(new: GitOid, branch: String, expect: Option<GitOid>) -> PushUpdate {
        PushUpdate {
            new,
            branch,
            expect,
        }
    }
}

/// What a push that succeeded did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PushOutcome {
    /// The remote moved.
    Sent,
    /// The remote held the commit already (git's porcelain `=`): nothing was sent.
    AlreadyThere,
}

/// What a push would add to a remote: each blob with its size and path, and the bytes on disk
/// of every object it adds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct NewObjects {
    /// Each blob: its id, its size in bytes, and a path it is at.
    pub blobs: Vec<(GitOid, u64, String)>,
    /// The bytes on disk of the objects the push adds: an upper bound of the pack.
    pub disk_usage: u64,
}

/// Why git failed, as the classifier reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransportError {
    /// No git to run (`E_GIT_UNSUPPORTED`, `git_missing`).
    GitMissing,
    /// A git older than 2.39 (`E_GIT_UNSUPPORTED`, `git_too_old`).
    GitTooOld {
        /// The version it reported.
        found: String,
    },
    /// The network or the host did not answer (`E_REMOTE_UNREACHABLE`).
    Unreachable {
        /// What failed.
        cause: Cause,
        /// The end of git's stderr, redacted.
        stderr_tail: String,
    },
    /// The remote or git refused (`E_REMOTE_REJECTED`).
    Rejected {
        /// Why.
        reason: RejectReason,
        /// Each refused ref and the reason the remote gave.
        refs: Vec<(String, String)>,
        /// The remote's own `remote:` lines, redacted.
        remote_messages: Vec<String>,
        /// git's exit status, when it exited.
        git_exit: Option<i32>,
        /// The end of git's stderr, redacted.
        stderr_tail: String,
        /// Whether the remote names a token variable that is not set.
        token_env_unset: bool,
        /// Whether the call sent the stored token of a login ([`Credential::stored`]): the
        /// credential the remote saw came from it, and git's helpers were not asked first.
        login_used: bool,
    },
    /// The push's lease failed: the branch moved since the last fetch (`E_REMOTE_DIVERGED`,
    /// `remote_moved`).
    Stale {
        /// The remote branch.
        branch: String,
    },
    /// The remote refused a push that is not a fast-forward (`E_REMOTE_DIVERGED`,
    /// `not_fast_forward`).
    NotFastForward {
        /// The remote branch.
        branch: String,
    },
    /// The remote is a SHA-256 repository (`E_GIT_UNSUPPORTED`, `sha256`).
    Sha256,
}

impl TransportError {
    /// Why no child was started, in words: `no git to run`, `git 2.30.0 is older than 2.39`.
    /// `None` for the failure of a git that ran.
    pub(crate) fn not_started(&self) -> Option<String> {
        match self {
            TransportError::GitMissing => Some("no git to run".to_owned()),
            TransportError::GitTooOld { found } => {
                let [major, minor] = MIN_GIT;
                Some(format!("git {found} is older than {major}.{minor}"))
            }
            _ => None,
        }
    }
}

/// What did not answer, as `details.cause` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cause {
    /// The host's name did not resolve: `dns`.
    Dns,
    /// The connection was refused or reset: `connect`.
    Connect,
    /// The connection or the transfer timed out: `timeout`.
    Timeout,
    /// The TLS handshake failed: `tls`.
    Tls,
    /// The remote hung up early: `disconnected`.
    Disconnected,
    /// ssh could not reach the host: `ssh`.
    Ssh,
}

impl Cause {
    /// The cause as `details.cause` writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Cause::Dns => "dns",
            Cause::Connect => "connect",
            Cause::Timeout => "timeout",
            Cause::Tls => "tls",
            Cause::Disconnected => "disconnected",
            Cause::Ssh => "ssh",
        }
    }
}

/// Why the remote or git refused, as `details.reason` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RejectReason {
    /// The credential was refused or missing: `auth`.
    Auth,
    /// No such repository, or none the credential can see: `not_found`.
    NotFound,
    /// A hook or a rule of the remote declined the push: `declined`.
    Declined,
    /// A failure git's messages do not explain: `unclassified`.
    Unclassified,
    /// A received object git's fsck refuses, a pack whose checksum does not match, or one a
    /// fetched ref reaches that is missing or unreadable: `bad_objects`.
    BadObjects,
}

impl RejectReason {
    /// The reason as `details.reason` writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            RejectReason::Auth => "auth",
            RejectReason::NotFound => "not_found",
            RejectReason::Declined => "declined",
            RejectReason::Unclassified => "unclassified",
            RejectReason::BadObjects => "bad_objects",
        }
    }
}

impl UrlRefused {
    /// The reason as `details.reason` writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            UrlRefused::CleartextHttp => "cleartext_http",
            UrlRefused::Scheme => "url_scheme",
            UrlRefused::CredentialInUrl => "credential_in_url",
            UrlRefused::OptionLike => "url_option",
        }
    }
}

/// The oldest git the transport runs, `[major, minor]`.
const MIN_GIT: [u32; 2] = [2, 39];

/// The variable that names the git binary, an absolute path.
const GIT_ENV: &str = "SWARMOPS_GIT";

/// The binary's file name on `PATH`.
const GIT_NAME: &str = if cfg!(windows) { "git.exe" } else { "git" };

/// What ends the options of every command that takes values after them.
const END_OF_OPTIONS: &str = "--end-of-options";

/// Where a remote's branches are, in its ref names.
const HEADS: &str = "refs/heads/";

/// The user name a token goes with over HTTPS (GitHub's for an installation token; a personal
/// token takes any).
const TOKEN_USER: &str = "x-access-token";

/// The longest host name a login is keyed by, in bytes (the DNS limit).
const HOST_MAX: usize = 253;

/// A repository's object directory, in its git directory.
const OBJECTS: &str = "objects";

/// The variables that point git at a push's quarantine ([`GitCli::quarantine_is_ancestor`]).
const OBJECT_DIRECTORY: &str = "GIT_OBJECT_DIRECTORY";
const ALTERNATE_OBJECT_DIRECTORIES: &str = "GIT_ALTERNATE_OBJECT_DIRECTORIES";

/// The mirror's directory of hooks, which does not exist: no hook runs.
const HOOKS_NONE: &str = "hooks-none";

/// The bytes of git's stderr kept while it runs: its end.
const STDERR_KEPT: usize = 64 << 10;

/// The variables `git rev-parse --local-env-vars` lists (git 2.43): each points git at another
/// repository, so none reaches a child.
const LOCAL_ENV_VARS: [&str; 16] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_INDEX_FILE",
    "GIT_NAMESPACE",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// Other variables no child gets: traces print headers, the token's among them, to the stderr
/// errors report; the locale is set to `C`, which the classifier reads.
const DROPPED_VARS: [&str; 5] = [
    "GIT_CURL_VERBOSE",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_MESSAGES",
];

/// Prefixes of the variables no child gets: every trace, and configuration entries the caller
/// set beside the dropped `GIT_CONFIG_COUNT`.
const DROPPED_PREFIXES: [&str; 3] = ["GIT_TRACE", "GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_"];

/// The caller's variables a serving child does not get besides those every child drops: they
/// point git at another configuration than the one `swarmops serve` gives it in the environment.
const SERVE_DROPPED_VARS: [&str; 2] = ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"];

/// What every child's environment sets: git's messages in English, no prompt (a missing
/// credential fails), and a stalled HTTP transfer ended after a minute below 1 KB/s.
const FIXED_ENV: [(&str, &str); 4] = [
    ("LC_ALL", "C"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_HTTP_LOW_SPEED_LIMIT", "1000"),
    ("GIT_HTTP_LOW_SPEED_TIME", "60"),
];

/// The configuration every command gets in its environment: git's writes fsynced, its
/// housekeeping in the foreground, protocol v2, no submodule, no credential in a URL, and every
/// received object checked by git's fsck (an error-level finding fails the fetch before any ref
/// moves; no `fsck.<id>` override), and a commit-graph kept after each fetch (G17's fetch ratio).
const CONFIG: [(&str, &str); 9] = [
    ("core.fsync", "all"),
    ("core.fsyncMethod", "fsync"),
    ("gc.autoDetach", "false"),
    ("protocol.version", "2"),
    ("fetch.recurseSubmodules", "false"),
    ("transfer.credentialsInUrl", "die"),
    ("fetch.fsckObjects", "true"),
    ("transfer.fsckObjects", "true"),
    ("fetch.writeCommitGraph", "true"),
];

/// The key of git's rule for an HTTP redirect (`initial` by default: the first request's is
/// followed). A call that carries a token sets it to `false`.
const FOLLOW_REDIRECTS: &str = "http.followRedirects";

/// `git fetch`'s fixed options, up to the URL.
const FETCH_FLAGS: [&str; 8] = [
    "fetch",
    "--no-tags",
    "--prune",
    "--no-write-fetch-head",
    "--no-auto-gc",
    "--no-recurse-submodules",
    "--no-show-forced-updates",
    END_OF_OPTIONS,
];

/// `git fetch`'s fixed options for a seed from a local repository, up to its path: no tag, no
/// `FETCH_HEAD`, no housekeeping, the objects kept as a pack whatever their number.
const SEED_FLAGS: [&str; 9] = [
    "-c",
    "transfer.unpackLimit=1",
    "fetch",
    "--quiet",
    "--no-tags",
    "--no-write-fetch-head",
    "--no-auto-gc",
    "--no-recurse-submodules",
    END_OF_OPTIONS,
];

/// The variable naming the transports git may use, and the local one a seed takes.
const ALLOW_PROTOCOL: &str = "GIT_ALLOW_PROTOCOL";
const FILE_PROTOCOL: &str = "file";

/// `git rev-list`'s closure check of a fetch's tips (read on stdin): every object they reach,
/// minus what the refs outside `refs/incoming/` reach; a missing one fails it, and no object is
/// checked against its id.
const CLOSED_FLAGS: [&str; 8] = [
    "rev-list",
    "--objects",
    "--missing=error",
    "--quiet",
    "--stdin",
    "--not",
    "--exclude=refs/incoming/*",
    "--all",
];

/// `git push`'s fixed options, before the lease: never `--force`.
const PUSH_FLAGS: [&str; 5] = [
    "push",
    "--porcelain",
    "--no-verify",
    "--no-follow-tags",
    "--no-signed",
];

/// The transport git uses for a remote, as `GIT_ALLOW_PROTOCOL` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Protocol {
    /// `https://`.
    Https,
    /// `ssh://` and the scp form.
    Ssh,
    /// `http://`, to loopback only.
    Http,
}

impl Protocol {
    /// The protocol of `scheme`, among those a remote may have.
    fn of(scheme: &str) -> Option<Protocol> {
        match scheme {
            "https" => Some(Protocol::Https),
            "ssh" => Some(Protocol::Ssh),
            "http" => Some(Protocol::Http),
            _ => None,
        }
    }

    /// Its name in `GIT_ALLOW_PROTOCOL`.
    fn as_str(self) -> &'static str {
        match self {
            Protocol::Https => "https",
            Protocol::Ssh => "ssh",
            Protocol::Http => "http",
        }
    }
}

/// What a command works on: the mirror, and the remote with its credential.
struct Call<'a> {
    /// The mirror, `GIT_DIR`; `None` for `ls-remote`.
    mirror: Option<&'a Path>,
    /// The remote it talks to; `None` for the mirror's own commands.
    remote: Option<(&'a RemoteUrl, &'a Credential)>,
}

/// A command ready to run, and what its output must not show.
struct Child {
    /// The command.
    command: Command,
    /// The token's forms.
    secrets: Secrets,
}

/// What is replaced in git's output: the token's forms (the header line, its base64 and the
/// token) and the mirror's path, given and canonical; longest first.
#[derive(Default)]
struct Secrets(Vec<String>);

impl Secrets {
    /// Adds `secret`, keeping the longest first, so that no shorter form cuts a longer one.
    fn add(&mut self, secret: String) {
        let at = self.0.partition_point(|kept| kept.len() >= secret.len());
        self.0.insert(at, secret);
    }

    /// `text` with every form replaced by `<redacted>`.
    fn redact(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for secret in self.0.iter().filter(|secret| !secret.is_empty()) {
            text = text.replace(secret.as_str(), "<redacted>");
        }
        text
    }
}

/// A child's stdin.
enum Input {
    /// None (`Stdio::null()`).
    Null,
    /// A pipe holding these lines, each a 40-hex object id SwarmOps wrote or read from a ref.
    Lines(Vec<String>),
}

/// What a child did.
struct Ran {
    /// Its exit.
    status: ExitStatus,
    /// Its stdout, raw.
    stdout: Vec<u8>,
    /// Its stdout as text, redacted (push's porcelain lines, rev-list's ids).
    porcelain: String,
    /// The end of its stderr ([`STDERR_KEPT`]), redacted.
    stderr: String,
}

/// Runs `command` with `input` on stdin, capturing stdout and the end of stderr.
fn run(command: &mut Command, input: &Input) -> Result<Ran, TransportError> {
    if matches!(input, Input::Lines(_)) {
        command.stdin(Stdio::piped());
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| TransportError::GitMissing)?;

    // 1. stdin written, stdout and stderr read, at once (a full pipe would stall git).
    let stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let (out, err) = thread::scope(|scope| {
        if let (Some(mut stdin), Input::Lines(lines)) = (stdin, input) {
            scope.spawn(move || {
                for line in lines {
                    if writeln!(stdin, "{line}").is_err() {
                        break;
                    }
                }
            });
        }
        let reader = scope.spawn(move || {
            let mut out = Vec::new();
            if let Some(stdout) = stdout.as_mut() {
                let _ = stdout.read_to_end(&mut out);
            }
            out
        });
        let err = stderr.as_mut().map_or_else(Vec::new, read_end);
        (reader.join().unwrap_or_default(), err)
    });

    // 2. Its exit.
    let status = child.wait().map_err(|_| TransportError::GitMissing)?;
    Ok(Ran {
        status,
        stdout: out,
        porcelain: String::new(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    })
}

/// The last [`STDERR_KEPT`] bytes `reader` gives, from a line's start when the front was cut.
fn read_end(reader: &mut impl Read) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut cut = false;
    let mut chunk = [0; 8192];
    loop {
        let read = match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        kept.extend_from_slice(&chunk[..read]);

        // Dropped from the front in large steps, so that keeping the end stays linear.
        if kept.len() > 2 * STDERR_KEPT {
            kept.drain(..kept.len() - STDERR_KEPT);
            cut = true;
        }
    }
    if kept.len() > STDERR_KEPT {
        kept.drain(..kept.len() - STDERR_KEPT);
        cut = true;
    }
    if !cut {
        return kept;
    }

    // The first line, which may hold part of a token redaction cannot see, goes too.
    let first_line = kept
        .iter()
        .position(|&byte| byte == b'\n')
        .map_or(kept.len(), |at| at + 1);
    kept.drain(..first_line);
    kept
}

/// `fixed` then `values`, as one argument list.
fn args<I>(fixed: &[&str], values: I) -> Vec<OsString>
where
    I: IntoIterator<Item = OsString>,
{
    fixed.iter().map(OsString::from).chain(values).collect()
}

/// The value of `key` in `env`.
fn lookup<'a>(env: &'a [(OsString, OsString)], key: &str) -> Option<&'a OsStr> {
    env.iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_os_str())
}

/// The binary: [`GIT_ENV`]'s absolute path when set, else the first [`GIT_NAME`] on `PATH`.
fn locate(env: &[(OsString, OsString)]) -> Option<PathBuf> {
    if let Some(named) = lookup(env, GIT_ENV).filter(|named| !named.is_empty()) {
        let named = PathBuf::from(named);
        return (named.is_absolute() && named.is_file()).then_some(named);
    }
    let path = lookup(env, "PATH")?;
    std::env::split_paths(path)
        .map(|dir| dir.join(GIT_NAME))
        .find(|candidate| candidate.is_file())
}

/// Whether a child inherits the caller's variable `key`.
fn kept(key: &OsStr) -> bool {
    let Some(key) = key.to_str() else {
        return true;
    };
    !(LOCAL_ENV_VARS.contains(&key)
        || DROPPED_VARS.contains(&key)
        || DROPPED_PREFIXES
            .iter()
            .any(|prefix| key.starts_with(prefix)))
}

/// The `[major, minor]` `text` starts with: `2.43.0`, `2.39.3 (Apple Git-146)`, `2.45.0.rc1`.
fn release(text: &str) -> Option<[u32; 2]> {
    let mut numbers = text.split(['.', ' ']).map(str::parse::<u32>);
    Some([numbers.next()?.ok()?, numbers.next()?.ok()?])
}

/// An authority's user (before its last `@`) and the rest.
fn split_user(authority: &str) -> (Option<&str>, &str) {
    match authority.rsplit_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, authority),
    }
}

/// The host of `host[:port]` or `[v6][:port]`, without brackets or port.
fn host_of(host_port: &str) -> &str {
    if let Some(bracketed) = host_port.strip_prefix('[') {
        return bracketed.split(']').next().unwrap_or_default();
    }
    host_port.split(':').next().unwrap_or_default()
}

/// The user and host of the scp form `[user@]host:path`: a `:` before any `/`, and not git's
/// `<transport>::<address>`. `None` for anything else (a local path among it).
fn scp_parts(url: &str) -> Option<(Option<&str>, &str)> {
    if url.contains("::") {
        return None;
    }
    let (before, _path) = url.split_once(':')?;
    if before.contains('/') {
        return None;
    }
    Some(split_user(before))
}

/// Whether `host` is a literal loopback address: `127.0.0.0/8` or `::1`.
fn is_loopback(host: &str) -> bool {
    host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
impl GitCli {
    /// A stand-in git in `dir`, for tests: a script that answers `git version` with
    /// `version` and exits 0 whatever else it is asked.
    pub(crate) fn reporting(dir: &Path, version: &str) -> GitCli {
        use std::os::unix::fs::PermissionsExt as _;

        let script =
            format!("#!/bin/sh\n[ \"$1\" = version ] && echo 'git version {version}'\nexit 0\n");
        GitCli::stand_in(dir, &script, std::fs::Permissions::from_mode(0o755))
    }

    /// A stand-in git in `dir`, for tests, that the host refuses to start: a file without
    /// its executable bits.
    pub(crate) fn unrunnable(dir: &Path) -> GitCli {
        use std::os::unix::fs::PermissionsExt as _;

        GitCli::stand_in(dir, "", std::fs::Permissions::from_mode(0o644))
    }

    /// The git of the file `dir/stand-in-git`, written with `bytes` and `mode`.
    fn stand_in(dir: &Path, bytes: &str, mode: std::fs::Permissions) -> GitCli {
        let binary = dir.join("stand-in-git");
        std::fs::write(&binary, bytes).expect("write the stand-in git");
        std::fs::set_permissions(&binary, mode).expect("set its mode");
        let env = [(OsString::from(GIT_ENV), binary.into_os_string())];
        GitCli::find_with_env(env).expect("the stand-in is a file")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::{OsStr, OsString};
    use std::path::Path;

    use super::{Call, Credential, GitCli, RemoteUrl, StoredToken, TransportError, host_key};

    /// A serving child gets `GIT_DIR` and the configuration `serve` gives it, never the caller's
    /// variables that point git at another repository or configuration.
    #[test]
    fn serve_command_cleans_the_environment() {
        // 1. A caller whose environment points git elsewhere.
        let path = std::env::var_os("PATH").expect("PATH is set");
        let caller: Vec<(OsString, OsString)> = [
            ("GIT_DIR", "/elsewhere.git"),
            ("GIT_CONFIG_GLOBAL", "/elsewhere/gitconfig"),
            ("GIT_CONFIG_SYSTEM", "/elsewhere/system"),
            ("GIT_CONFIG_KEY_0", "core.hooksPath"),
            ("GIT_CONFIG_VALUE_0", "/elsewhere/hooks"),
            ("HOME", "/home/serving"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .chain([("PATH".into(), path)])
        .collect();
        let git = GitCli::find_with_env(caller).expect("git on PATH");

        // 2. The child: its repository, its configuration, and what the caller gave it.
        let git_dir = Path::new("/srv/so/acme/git/serve.git");
        let config = [("receive.fsckObjects", OsStr::new("true"))];
        let command = git
            .serve_command(git_dir, &config)
            .expect("a git new enough");
        let env: BTreeMap<&OsStr, Option<&OsStr>> = command.get_envs().collect();
        let value = |key: &str| env.get(OsStr::new(key)).copied().flatten();
        assert_eq!(value("GIT_DIR"), Some(git_dir.as_os_str()), "{env:?}");
        assert_eq!(command.get_current_dir(), Some(git_dir));
        assert_eq!(value("GIT_CONFIG_GLOBAL"), None, "{env:?}");
        assert_eq!(value("GIT_CONFIG_SYSTEM"), None, "{env:?}");
        assert_eq!(value("HOME"), Some(OsStr::new("/home/serving")), "{env:?}");

        // 3. The configuration, in the environment alone: the fixed entries, then serve's.
        let count: usize = value("GIT_CONFIG_COUNT")
            .and_then(OsStr::to_str)
            .and_then(|count| count.parse().ok())
            .expect("GIT_CONFIG_COUNT");
        let entries: Vec<(&OsStr, &OsStr)> = (0..count)
            .map(|n| {
                let key = value(&format!("GIT_CONFIG_KEY_{n}")).expect("a key");
                let value = value(&format!("GIT_CONFIG_VALUE_{n}")).expect("a value");
                (key, value)
            })
            .collect();
        assert_eq!(
            entries.last(),
            Some(&(OsStr::new("receive.fsckObjects"), OsStr::new("true"))),
            "{entries:?}"
        );
        assert!(
            !entries
                .iter()
                .any(|(_, value)| *value == OsStr::new("/elsewhere/hooks")),
            "{entries:?}"
        );
        assert_eq!(command.get_args().count(), 0, "no argument of the caller's");
    }

    /// A serving child is built only for a git of the oldest release served or a newer one; an
    /// older one is refused with the version it reported, in words that name both.
    #[test]
    fn serve_command_checks_the_version() {
        let dir = tempfile::tempdir().expect("a directory");
        let git_dir = Path::new("/srv/so/acme/git/serve.git");

        // 1. The oldest release served.
        let (oldest, older) = (dir.path().join("oldest"), dir.path().join("older"));
        for made in [&oldest, &older] {
            std::fs::create_dir(made).expect("a directory");
        }
        let served = GitCli::reporting(&oldest, "2.39.0").serve_command(git_dir, &[]);
        assert!(served.is_ok(), "{served:?}");

        // 2. One release older.
        let refused = GitCli::reporting(&older, "2.38.5")
            .serve_command(git_dir, &[])
            .expect_err("an old git");
        let found = "2.38.5".to_owned();
        assert_eq!(refused, TransportError::GitTooOld { found });
        assert_eq!(
            refused.not_started().as_deref(),
            Some("git 2.38.5 is older than 2.39")
        );
    }

    /// The key of a login's host is strict: lower-cased, the scheme's own port left out and
    /// every other one kept, and no key for an authority that is not a host and a port as one
    /// writes them. An ssh remote has none.
    #[test]
    fn host_key_is_strict() {
        // 1. Accepted: the case folded, and only the scheme's own port stripped.
        for (authority, https, key) in [
            ("github.com", true, "github.com"),
            ("GitHub.COM", true, "github.com"),
            ("github.com:443", true, "github.com"),
            ("github.com:443", false, "github.com:443"),
            ("127.0.0.1:80", false, "127.0.0.1"),
            ("127.0.0.1:80", true, "127.0.0.1:80"),
            ("127.0.0.1:8080", false, "127.0.0.1:8080"),
            ("git.example.com:8443", true, "git.example.com:8443"),
            ("host.example:65535", true, "host.example:65535"),
            ("[::1]", false, "[::1]"),
            ("[::1]:9418", false, "[::1]:9418"),
            ("[2001:DB8::1]:443", true, "[2001:db8::1]"),
            // A trailing dot is another key than the bare name's: equal keys alone match.
            ("github.com.", true, "github.com."),
        ] {
            assert_eq!(
                host_key(authority, https).as_deref(),
                Some(key),
                "{authority}"
            );
        }

        // 2. Refused: nothing is cut off to make a key.
        let long = "a".repeat(254);
        for authority in [
            "",
            ":443",
            "github.com?x",
            "github.com#x",
            "github.com:",
            "github.com:0443",
            "github.com:0",
            "github.com:70000",
            "github.com:123456",
            "github.com:44a",
            "github.com:443:443",
            "a%2eb",
            "user@github.com",
            "github.com ",
            "git_hub.com",
            "gith\u{fc}b.com",
            "[::1",
            "[::1]x",
            "[::1]:",
            "[github.com]",
            "[::1%25en0]",
            "::1",
            long.as_str(),
        ] {
            for https in [true, false] {
                assert_eq!(host_key(authority, https), None, "{authority:?}");
            }
        }

        // 3. A URL's key is its authority's; ssh, in either form, has none.
        for (url, key) in [
            ("https://github.com/a/b.git", Some("github.com")),
            ("https://GitHub.com:443/a/b.git", Some("github.com")),
            ("https://github.com", Some("github.com")),
            ("https://github.com:8443/a/b.git", Some("github.com:8443")),
            ("http://127.0.0.1:8080/a.git", Some("127.0.0.1:8080")),
            ("http://127.0.0.1:80/a.git", Some("127.0.0.1")),
            ("http://[::1]:9418/a.git", Some("[::1]:9418")),
            ("https://github.com?x", None),
            ("https://github.com:0443/a/b.git", None),
            ("https://github.com:/a/b.git", None),
            ("ssh://git@github.com/a/b.git", None),
            ("ssh://git@ssh.github.com:443/a/b.git", None),
            ("git@github.com:a/b.git", None),
        ] {
            let url = RemoteUrl::parse(url).unwrap_or_else(|why| panic!("{url}: {why:?}"));
            assert_eq!(url.credential_host().as_deref(), key, "{url:?}");
        }
    }

    /// A stored token becomes a header only for a remote that has a host key: an ssh remote and
    /// a URL whose authority has none get no header, and a failure there is not said to have
    /// used the login. The token is in no `Debug` text of the credential.
    #[test]
    fn a_stored_token_goes_only_to_a_url_with_a_host_key() {
        const STORED: &str = "stored-token-not-a-secret";
        let path = std::env::var_os("PATH").expect("PATH is set");
        let git = GitCli::find_with_env([("PATH".into(), path)]).expect("git on PATH");
        let cred = Credential {
            token_env: None,
            stored: Some(StoredToken::new(STORED.to_owned())),
        };
        let shown = format!("{cred:?}");
        assert!(!shown.contains(STORED), "{shown}");
        assert!(shown.contains("StoredToken(<redacted>)"), "{shown}");

        // The header's keys in the environment of a child for `url`, and whether a failure of
        // that call would name the login.
        let sent = |url: &str, cred: &Credential| {
            let url = RemoteUrl::parse(url).unwrap_or_else(|why| panic!("{url}: {why:?}"));
            let call = Call {
                mirror: None,
                remote: Some((&url, cred)),
            };
            let child = git.command(&call, &[]).expect("a git new enough");
            let headers: Vec<String> = child
                .command
                .get_envs()
                .filter_map(|(_, value)| value?.to_str().map(str::to_owned))
                .filter(|value| value.to_ascii_lowercase().ends_with(".extraheader"))
                .collect();
            let leaked = child
                .command
                .get_envs()
                .filter_map(|(_, value)| value?.to_str())
                .any(|value| value.contains(STORED));
            assert!(
                !leaked,
                "the token itself is in the environment for {url:?}"
            );
            let named = super::stored(&url, cred).is_some();
            (headers, named)
        };

        // 1. An https remote: one header, for its URL.
        let https = "https://git.example.com/a/b.git";
        assert_eq!(
            sent(https, &cred),
            (vec![format!("http.{https}.extraHeader")], true)
        );

        // 2. ssh, and an authority with no key: none.
        for url in [
            "ssh://git@git.example.com/a/b.git",
            "git@git.example.com:a/b.git",
            "https://git.example.com:0443/a/b.git",
            "https://git.example.com?x",
        ] {
            assert_eq!(sent(url, &cred), (Vec::new(), false), "{url}");
        }

        // 3. A named variable, set or not, and an empty stored token: none of the login.
        let named = Credential {
            token_env: Some("SWARMOPS_TEST_NO_SUCH_TOKEN".to_owned()),
            stored: cred.stored.clone(),
        };
        assert_eq!(sent(https, &named), (Vec::new(), false));
        let empty = Credential {
            token_env: None,
            stored: Some(StoredToken::new(String::new())),
        };
        assert_eq!(sent(https, &empty), (Vec::new(), false));
    }
}

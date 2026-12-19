//! The crate's own reader and writer of repositories ([`GixSource`], [`GixSink`], [`git_hash`])
//! held to gix, the library that read and wrote them before: the same hash for the same bytes,
//! the same answer from every fixture's objects and refs, the same answers to one run of a
//! sink's calls, and objects the one writes read by the other.
//!
//! The answers are compared by what a caller can tell apart: values, and the kind of a refusal
//! with what it names. The words of a reason are each implementation's own.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use swarmops_git::{
    BranchUpdate, GitOid, GitSink, GitSource, GixSink, GixSource, RawKind, SinkError, SourceError,
    Stored, git_hash,
};
use swarmops_testkit::git;

use crate::support::{OracleSink, OracleSource, oracle_sha1};

/// A source of bytes that is the same in every run.
struct Bytes(u64);

impl Bytes {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// `len` bytes, of few values when `plain` so that they deflate.
    fn take(&mut self, len: usize, plain: bool) -> Vec<u8> {
        (0..len)
            .map(|_| {
                let byte = self.next().to_le_bytes()[0];
                if plain { b'a' + byte % 3 } else { byte }
            })
            .collect()
    }
}

const KINDS: [RawKind; 4] = [RawKind::Blob, RawKind::Tree, RawKind::Commit, RawKind::Tag];

/// A refusal of a source, without its reason's words.
fn source_refusal(error: &SourceError) -> String {
    match error {
        SourceError::NotARepo { .. } => "NotARepo".to_owned(),
        SourceError::Corrupt { oid, .. } => format!("Corrupt {oid}"),
        SourceError::Io { .. } => "Io".to_owned(),
        other => format!("{other:?}"),
    }
}

fn source_answer<T: std::fmt::Debug>(answer: &Result<T, SourceError>) -> String {
    match answer {
        Ok(value) => format!("{value:?}"),
        Err(error) => source_refusal(error),
    }
}

/// A refusal of a sink, without its reason's words.
fn sink_refusal(error: &SinkError) -> String {
    match error {
        SinkError::NotARepo { .. } => "NotARepo".to_owned(),
        SinkError::Corrupt { oid, .. } => format!("Corrupt {oid}"),
        SinkError::Read { what, .. } => format!("Read {what}"),
        SinkError::Write { what, .. } => format!("Write {what}"),
        other => format!("{other:?}"),
    }
}

fn sink_answer<T: std::fmt::Debug>(answer: &Result<T, SinkError>) -> String {
    match answer {
        Ok(value) => format!("{value:?}"),
        Err(error) => sink_refusal(error),
    }
}

/// The ids of the loose objects in the git directory `repo`, by their files' names.
fn loose_ids(repo: &Path) -> Vec<GitOid> {
    let mut ids = Vec::new();
    let Ok(fan_outs) = fs::read_dir(repo.join("objects")) else {
        return ids;
    };
    for fan_out in fan_outs.flatten() {
        let Ok(files) = fs::read_dir(fan_out.path()) else {
            continue;
        };
        for file in files.flatten() {
            let hex = format!(
                "{}{}",
                fan_out.file_name().to_string_lossy(),
                file.file_name().to_string_lossy()
            );
            ids.extend(hex.parse::<GitOid>().ok());
        }
    }
    ids
}

/// The ids every pack index under `repo` lists, as `git show-index` prints them.
fn packed_ids(repo: &Path) -> Vec<GitOid> {
    let mut ids = Vec::new();
    let Ok(packs) = fs::read_dir(repo.join("objects/pack")) else {
        return ids;
    };
    for pack in packs.flatten() {
        let path = pack.path();
        if path.extension().is_none_or(|extension| extension != "idx") {
            continue;
        }
        let index = fs::File::open(&path).unwrap();
        let listed = std::process::Command::new("git")
            .arg("show-index")
            .stdin(index)
            .output()
            .expect("run git show-index");
        assert!(listed.status.success(), "git show-index {}", path.display());
        for line in String::from_utf8_lossy(&listed.stdout).lines() {
            let hex = line.split(' ').nth(1).expect("an id on each line");
            ids.push(hex.parse().unwrap());
        }
    }
    ids
}

/// The ids to read from `fixture`, whose git directory is `repo`: its manifest's objects, its
/// loose files', its packs', and one no repository holds.
fn fixture_ids(fixture: &git::GitFixture, repo: &Path) -> BTreeSet<GitOid> {
    let mut ids: BTreeSet<GitOid> = BTreeSet::new();
    if let Some(manifest) = &fixture.manifest {
        let commits = manifest.commits.iter().map(|commit| &commit.oid);
        let named = commits
            .chain(manifest.trees.keys())
            .chain(manifest.blobs.keys())
            .chain(manifest.refs.values());
        ids.extend(named.filter_map(|hex| hex.parse::<GitOid>().ok()));
    }
    ids.extend(loose_ids(repo));
    ids.extend(packed_ids(repo));
    ids.insert(NOTHING.parse().unwrap());
    ids
}

/// The names to resolve in `fixture`: every ref of its manifest in full and cut short, and
/// names that are no ref's.
fn fixture_names(fixture: &git::GitFixture) -> BTreeSet<String> {
    let mut probes: BTreeSet<String> = ["HEAD", "FETCH_HEAD", "main", "origin", "v1", ""]
        .into_iter()
        .chain([
            "main~3",
            "a..b",
            "refs/heads/",
            "/",
            "refs",
            "@",
            "heads/main",
        ])
        .map(str::to_owned)
        .collect();
    if let Some(manifest) = &fixture.manifest {
        for full in manifest.refs.keys() {
            let mut rest = full.as_str();
            probes.insert(rest.to_owned());
            while let Some((_, shorter)) = rest.split_once('/') {
                probes.insert(shorter.to_owned());
                rest = shorter;
            }
        }
    }
    probes
}

/// An id no object of these tests has.
const NOTHING: &str = "0123456789abcdef0123456789abcdef01234567";

/// The crate's SHA-1 gives every object the id gix's gives it.
#[test]
fn objects_hash_as_gix_hashes_them() {
    let mut bytes = Bytes(0x9e37_79b9_7f4a_7c15);
    let mut compared = 0;
    let lengths = (0..300).chain([1 << 12, (1 << 16) - 1, 1 << 16, 1_000_003]);
    for len in lengths {
        let content = bytes.take(len, len % 2 == 0);
        for kind in KINDS {
            let own = GitOid::of(kind, &content);
            assert_eq!(own, oracle_sha1(kind, &content), "{kind} of {len} bytes");
            assert_eq!(own, Some(git_hash(kind, &content)));
            compared += 1;
        }
    }
    assert_eq!(compared, 1216);
}

/// Every fixture opens, or is refused, as gix opened or refused it; and where it opens, every
/// object its manifest names, every loose file and every id its packs list reads the same, an
/// absent id is missing from both, and every ref and every short form of one resolves alike.
#[test]
fn every_fixture_reads_as_gix_reads_it() {
    let (mut opened, mut objects, mut names) = (0, 0, 0);
    for name in git::names() {
        let fixture = git::fixture(&name);
        let Some(repo) = &fixture.repo else {
            continue;
        };
        let own = GixSource::open(repo);
        let gix = OracleSource::open(repo);
        let (own, gix) = match (own, gix) {
            (Ok(own), Ok(gix)) => (own, gix),
            (own, gix) => {
                let own = own.err().map(|error| source_refusal(&error));
                let gix = gix.err().map(|error| source_refusal(&error));
                assert_eq!(own, gix, "{name}: opening");
                assert!(own.is_some(), "{name}: both refuse it");
                continue;
            }
        };
        opened += 1;

        // 1. Objects: the manifest's, the loose files', the packs', and one no repository holds.
        let ids = fixture_ids(&fixture, repo);
        for &id in &ids {
            let (own_header, gix_header) = (own.header(id), gix.header(id));
            assert_eq!(
                source_answer(&own_header),
                source_answer(&gix_header),
                "{name}: header of {id}"
            );
            let (own_read, gix_read) = (own.read(id), gix.read(id));
            assert!(
                source_answer(&own_read) == source_answer(&gix_read),
                "{name}: read of {id}: {} and {}",
                source_answer(&own_read.map(|(kind, bytes)| (kind, bytes.len()))),
                source_answer(&gix_read.map(|(kind, bytes)| (kind, bytes.len())))
            );
            let hex = id.to_string();
            assert_eq!(
                source_answer(&own.resolve(&hex)),
                source_answer(&gix.resolve(&hex)),
                "{name}: resolve {hex}"
            );
            objects += 1;
        }

        // 2. Names: every ref in full and cut short, and names that are no ref's.
        let probes = fixture_names(&fixture);
        for probe in &probes {
            assert_eq!(
                source_answer(&own.resolve(probe)),
                source_answer(&gix.resolve(probe)),
                "{name}: resolve {probe:?}"
            );
            names += 1;
        }
    }
    assert!(opened >= 10, "{opened} fixtures opened");
    assert!(objects >= 200, "{objects} objects compared");
    assert!(names >= 200, "{names} names compared");
}

/// The objects one run of calls writes: of every kind, empty, small, long and plain, long and
/// random.
fn objects() -> Vec<(RawKind, Vec<u8>)> {
    let mut bytes = Bytes(0x2545_f491_4f6c_dd1d);
    let mut objects = vec![(RawKind::Blob, Vec::new()), (RawKind::Tree, Vec::new())];
    for (nth, kind) in KINDS.into_iter().cycle().take(24).enumerate() {
        let len = [1, 7, 100, 4096, 70_000, 300_000][nth % 6];
        objects.push((kind, bytes.take(len, nth % 2 == 0)));
    }
    objects
}

/// What `sink` answers to one run of calls over `objects`, each answer a line.
fn transcript(sink: &mut dyn GitSink, objects: &[(RawKind, Vec<u8>)]) -> Vec<String> {
    let mut lines = vec![format!("format {:?}", sink.object_format())];
    let ids: Vec<GitOid> = (objects.iter())
        .map(|(kind, bytes)| git_hash(*kind, bytes))
        .collect();
    for ((kind, bytes), id) in objects.iter().zip(&ids) {
        lines.push(format!("stored {id}: {}", sink_answer(&sink.stored(*id))));
        let written = sink.write_object(*kind, bytes);
        lines.push(format!("write {kind}: {}", sink_answer(&written)));
        lines.push(format!("stored {id}: {}", sink_answer(&sink.stored(*id))));
        let read = sink.read(*id).map(|(kind, read)| (kind, read == *bytes));
        lines.push(format!("read {id}: {}", sink_answer(&read)));
    }
    let nothing: GitOid = NOTHING.parse().unwrap();
    let (first, last) = (ids[0], ids[ids.len() - 1]);
    lines.push(format!(
        "read nothing: {}",
        sink_answer(&sink.read(nothing))
    ));
    lines.push(format!("sync: {}", sink_answer(&sink.sync(&ids))));
    let partly = sink.sync(&[first, nothing]);
    lines.push(format!("sync nothing: {}", sink_answer(&partly)));
    for name in [
        "main",
        "topic/one",
        "topic",
        "topic/one/two",
        "a..b",
        "",
        "x.lock",
        "HEAD",
    ] {
        lines.push(format!(
            "branch {name:?}: {}",
            sink_answer(&sink.branch(name))
        ));
        for (expected, new) in [(None, first), (None, last), (Some(first), last)] {
            let moved = sink.cas_branch(name, expected, new);
            lines.push(format!(
                "cas {name:?} {expected:?} {new}: {}",
                sink_answer(&moved)
            ));
        }
        let to_nothing = sink.cas_branch(name, Some(last), nothing);
        lines.push(format!(
            "cas {name:?} to nothing: {}",
            sink_answer(&to_nothing)
        ));
        lines.push(format!(
            "branch {name:?}: {}",
            sink_answer(&sink.branch(name))
        ));
        lines.push(format!("tag {name:?}: {}", sink_answer(&sink.tag(name))));
        let tagged = sink.cas_tag(name, None, first);
        lines.push(format!("tag {name:?} {first}: {}", sink_answer(&tagged)));
        lines.push(format!("tag {name:?}: {}", sink_answer(&sink.tag(name))));
    }
    lines.push(format!("checked out: {}", sink_answer(&sink.checked_out())));
    lines
}

/// One run of a sink's calls gets the same answers from the crate's writer as from gix's, each
/// in an empty repository of its own; and each then reads every object the other wrote, as a
/// source too.
#[test]
fn a_sink_answers_as_gix_answered() {
    let objects = objects();
    let (ours, theirs) = (git::empty_repository(), git::empty_repository());
    let own = transcript(&mut GixSink::open(&ours.dir).unwrap(), &objects);
    let gix = transcript(&mut OracleSink::open(&theirs.dir).unwrap(), &objects);
    assert_eq!(own.len(), gix.len());
    for (own, gix) in own.iter().zip(&gix) {
        assert_eq!(own, gix);
    }
    assert!(own.len() > 150, "{} answers", own.len());

    // Each reads what the other wrote: gix inflates this crate's loose objects, and this crate
    // gix's.
    let own_sink = GixSink::open(&theirs.dir).unwrap();
    let own_source = GixSource::open(&theirs.dir).unwrap();
    let gix_sink = OracleSink::open(&ours.dir).unwrap();
    let gix_source = OracleSource::open(&ours.dir).unwrap();
    for (kind, bytes) in &objects {
        let id = git_hash(*kind, bytes);
        let want = Ok((*kind, bytes.clone()));
        assert!(own_sink.read(id) == want, "{id}: gix's file, the sink");
        let read = own_source.read(id);
        assert!(
            read.is_ok_and(|read| read == (*kind, bytes.clone())),
            "{id}: gix's file"
        );
        assert!(
            gix_sink.read(id) == want,
            "{id}: this crate's file, gix's sink"
        );
        let read = gix_source.read(id);
        assert!(
            read.is_ok_and(|read| read == (*kind, bytes.clone())),
            "{id}"
        );
        let len = u64::try_from(bytes.len()).unwrap();
        assert_eq!(own_source.header(id), Ok((*kind, len)));
        assert_eq!(gix_source.header(id), Ok((*kind, len)));
        assert_eq!(own_sink.stored(id), Ok(Stored::Loose));
    }
    for name in ["main", "topic"] {
        assert_eq!(own_sink.branch(name), gix_sink.branch(name), "{name}");
        assert_eq!(
            source_answer(&own_source.resolve(name)),
            source_answer(&gix_source.resolve(name)),
            "{name}"
        );
    }
}

/// A loose object's file whose header is `header` and whose bytes are `content`, deflated by
/// the test kit (stored blocks), whatever the header says.
fn testkit_loose(header: &[u8], content: &[u8]) -> Vec<u8> {
    let scratch = git::empty_repository();
    let path = git::write_loose_object(&scratch.dir, NOTHING, &[header, content].concat());
    fs::read(path).unwrap()
}

/// A loose file that is damaged is the same answer from both: emptied, cut short, not zlib at
/// all, and the stream of another object.
#[test]
fn a_damaged_loose_object_is_refused_as_gix_refused_it() {
    let repo = git::empty_repository();
    let mut sink = GixSink::open(&repo.dir).unwrap();
    let mut bytes = Bytes(7);
    let content = bytes.take(5000, true);
    let id = sink.write_object(RawKind::Blob, &content).unwrap();
    let other = sink.write_object(RawKind::Blob, b"another\n").unwrap();
    let file = |id: GitOid| -> PathBuf {
        let hex = id.to_string();
        repo.dir.join("objects").join(&hex[..2]).join(&hex[2..])
    };
    let whole = fs::read(file(id)).unwrap();
    let damages: Vec<(&str, Vec<u8>)> = vec![
        ("emptied", Vec::new()),
        ("cut short", whole[..whole.len() / 2].to_vec()),
        ("its checksum lost", whole[..whole.len() - 4].to_vec()),
        ("its checksum cut", whole[..whole.len() - 1].to_vec()),
        ("its last data cut", whole[..whole.len() - 5].to_vec()),
        ("a short one's checksum lost", {
            let short = fs::read(file(other)).unwrap();
            short[..short.len() - 4].to_vec()
        }),
        ("its checksum wrong", {
            let mut wrong = whole.clone();
            let last = wrong.len() - 1;
            wrong[last] ^= 0xff;
            wrong
        }),
        ("bytes after its end", [whole.as_slice(), b"more"].concat()),
        (
            "longer than its header says",
            testkit_loose(b"blob 4999\0", &content),
        ),
        (
            "shorter than its header says",
            testkit_loose(b"blob 5001\0", &content),
        ),
        (
            "no zlib stream",
            b"plain words, not deflated at all".to_vec(),
        ),
        ("another object's", fs::read(file(other)).unwrap()),
        ("a byte flipped", {
            let mut flipped = whole.clone();
            flipped[whole.len() / 2] ^= 0x10;
            flipped
        }),
    ];
    for (what, damaged) in damages {
        let path = file(id);
        fs::remove_file(&path).unwrap();
        fs::write(&path, damaged).unwrap();
        let own_sink = GixSink::open(&repo.dir).unwrap();
        let gix_sink = OracleSink::open(&repo.dir).unwrap();
        let own = sink_answer(&own_sink.read(id).map(|(kind, read)| (kind, read.len())));
        let gix = sink_answer(&gix_sink.read(id).map(|(kind, read)| (kind, read.len())));
        assert_eq!(own, gix, "{what}: the sinks");
        let own_source = GixSource::open(&repo.dir).unwrap();
        let gix_source = OracleSource::open(&repo.dir).unwrap();
        let own = source_answer(&own_source.read(id).map(|(kind, read)| (kind, read.len())));
        let gix = source_answer(&gix_source.read(id).map(|(kind, read)| (kind, read.len())));
        assert_eq!(own, gix, "{what}: the sources");
    }

    // A header that names no kind, or no length, is damage to this crate (`Corrupt`, so that a
    // sink writes the object again), where gix called it a failed read; and a length written
    // with a leading zero, which git refuses and gix read, is damage too.
    let headers: [(&[u8], bool); 4] = [
        (b"note 5000\0", true),
        (b"blob \0", true),
        (b"blob5000\0", true),
        (b"blob 05000\0", false),
    ];
    for (header, gix_refuses) in headers {
        let named = String::from_utf8_lossy(header);
        let path = file(id);
        fs::remove_file(&path).unwrap();
        fs::write(&path, testkit_loose(header, &content)).unwrap();
        let own = GixSink::open(&repo.dir).unwrap().read(id);
        let own = sink_answer(&own.map(|(kind, read)| (kind, read.len())));
        assert_eq!(own, format!("Corrupt {id}"), "{named}");
        let gix = OracleSink::open(&repo.dir).unwrap().read(id);
        assert_eq!(gix.is_err(), gix_refuses, "{named}: gix");
        let own = GixSource::open(&repo.dir).unwrap().header(id);
        assert_eq!(source_answer(&own), format!("Corrupt {id}"), "{named}");
        assert_eq!(
            sink.write_object(RawKind::Blob, &content),
            Ok(id),
            "{named}"
        );
        let read = sink.read(id);
        assert!(
            read.is_ok_and(|(_, read)| read == content),
            "{named}: written again"
        );
    }
}

/// A ref moved and deleted by full name, loose and in `packed-refs`, answers the same.
#[test]
fn refs_move_and_go_as_through_gix() {
    let fixture = git::fixture("refs");
    let (repo, manifest) = (
        fixture.repo.as_ref().unwrap(),
        fixture.manifest.as_ref().unwrap(),
    );
    let other = git::fixture("refs");
    let other_repo = other.repo.as_ref().unwrap();
    let mut own = GixSink::open(repo).unwrap();
    let mut gix = OracleSink::open(other_repo).unwrap();
    let tip: GitOid = manifest.commits[0].oid.parse().unwrap();
    let mut compared = 0;
    let mut names: Vec<String> = manifest.refs.keys().cloned().collect();
    names.extend(
        [
            "refs/remotes/origin/new",
            "refs/heads/push/x",
            "refs/a..b",
            "HEAD",
            "x",
        ]
        .map(str::to_owned),
    );
    for full in &names {
        let now = manifest
            .refs
            .get(full)
            .and_then(|hex| hex.parse::<GitOid>().ok());
        for (expected, new) in [
            (Some(GitOid::NULL), Some(tip)),
            (now, Some(tip)),
            (Some(tip), None),
            (None, None),
            (None, Some(tip)),
        ] {
            let ours = own.cas_ref(full, expected, new);
            let theirs = gix.cas_ref(full, expected, new);
            assert_eq!(
                sink_answer(&ours),
                sink_answer(&theirs),
                "{full}: {expected:?} to {new:?}"
            );
            compared += 1;
        }
    }
    assert!(compared >= 30, "{compared} moves compared");
    assert!(matches!(
        own.cas_ref("refs/heads/fresh", None, Some(tip)),
        Ok(BranchUpdate::Applied)
    ));

    // What is left is the same repository to git: the same refs, the same values.
    let listed = |repo: &Path| {
        let output = std::process::Command::new("git")
            .arg("--git-dir")
            .arg(repo)
            .args(["for-each-ref", "--format=%(refname) %(objectname)"])
            .output()
            .expect("run git for-each-ref");
        String::from_utf8_lossy(&output.stdout).replace("refs/heads/fresh ", "refs/heads/unlisted ")
    };
    let (ours, theirs) = (listed(repo), listed(other_repo));
    let ours: Vec<&str> = ours
        .lines()
        .filter(|line| !line.starts_with("refs/heads/unlisted"))
        .collect();
    let theirs: Vec<&str> = theirs.lines().collect();
    assert_eq!(ours, theirs);
}

/// The empty bare repository the crate makes is the one gix made, to git: the same directories
/// (gix's sample hooks, its `description` and its `info/exclude` aside, which no command needs),
/// the same `HEAD` and the same configuration; and both sinks open it.
#[test]
fn an_empty_repository_is_made_as_gix_made_it() {
    let temp = tempfile::tempdir().unwrap();
    let (ours, theirs) = (temp.path().join("ours.git"), temp.path().join("theirs.git"));
    GixSink::create_bare(&ours).unwrap();
    OracleSink::create_bare(&theirs).unwrap();

    let entries = |repo: &Path| -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut dirs = vec![repo.to_owned()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                let name = path.strip_prefix(repo).unwrap().display().to_string();
                if name == "hooks" || name == "description" || name == "info" {
                    continue;
                }
                if path.is_dir() {
                    dirs.push(path);
                }
                found.insert(name);
            }
        }
        found
    };
    assert_eq!(entries(&ours), entries(&theirs));
    assert_eq!(
        fs::read(ours.join("HEAD")).unwrap(),
        fs::read(theirs.join("HEAD")).unwrap()
    );
    let config = |repo: &Path| -> BTreeSet<String> {
        let output = std::process::Command::new("git")
            .args(["config", "--list", "--file"])
            .arg(repo.join("config"))
            .output()
            .expect("run git config");
        assert!(output.status.success());
        let listed = String::from_utf8_lossy(&output.stdout);
        listed.lines().map(str::to_ascii_lowercase).collect()
    };
    assert_eq!(config(&ours), config(&theirs));

    for repo in [&ours, &theirs] {
        assert!(GixSink::open(repo).is_ok());
        assert!(OracleSink::open(repo).is_ok());
        assert_eq!(GixSink::open(repo).unwrap().checked_out(), Ok(None));
    }
    // A directory that holds something is refused by both, and left as it is.
    for made in [
        GixSink::create_bare(&ours),
        OracleSink::create_bare(&theirs),
    ] {
        assert!(
            matches!(&made, Err(SinkError::Write { what, .. }) if what == "ours.git" || what == "theirs.git"),
            "{made:?}"
        );
    }
}

/// A quarantine's objects are read before the repository's, by both: one only the quarantine
/// holds, one both hold, and one neither does.
#[test]
fn a_quarantine_reads_as_through_gix() {
    let (repo, apart) = (git::empty_repository(), git::empty_repository());
    let quarantine = apart.dir.join("objects");
    let mut held = GixSink::open(&repo.dir).unwrap();
    let mut pushed = GixSink::open(&apart.dir).unwrap();
    let both = held.write_object(RawKind::Blob, b"both\n").unwrap();
    assert_eq!(pushed.write_object(RawKind::Blob, b"both\n"), Ok(both));
    let new = pushed.write_object(RawKind::Tree, b"").unwrap();

    let own = GixSource::open_quarantine(&repo.dir, &quarantine).unwrap();
    let gix = OracleSource::open_quarantine(&repo.dir, &quarantine).unwrap();
    for id in [both, new, NOTHING.parse().unwrap()] {
        assert_eq!(
            source_answer(&own.header(id)),
            source_answer(&gix.header(id)),
            "{id}"
        );
        assert_eq!(
            source_answer(&own.read(id)),
            source_answer(&gix.read(id)),
            "{id}"
        );
    }
    assert_eq!(own.read(new), Ok((RawKind::Tree, Vec::new())));
    assert_eq!(
        GixSource::open(&repo.dir).unwrap().read(new),
        Err(SourceError::Missing { oid: new })
    );

    // A quarantine that is not there is refused by both.
    let absent = apart.dir.join("absent");
    let own = GixSource::open_quarantine(&repo.dir, &absent).map(|_| ());
    let gix = OracleSource::open_quarantine(&repo.dir, &absent).map(|_| ());
    assert_eq!(source_answer(&own), source_answer(&gix));
    assert_eq!(source_answer(&own), "Io");
}

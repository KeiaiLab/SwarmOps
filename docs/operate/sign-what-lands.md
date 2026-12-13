# Sign what lands

After this page the operator requires a signature on lands onto selected refs through
`signing.toml`: the lander's key signs the changeset outside the writer lock.

**You need:** SwarmOps 0.13.0 or newer (`swarmops --version`).

Commands and outputs here follow the [conventions of the operations guide](../operations.md#how-to-read-these-pages).

## The signing policy

A store whose root holds a `signing.toml` requires a signature on lands onto the refs its
`[[target]]` tables name. The file is read on every write and a change applies to the next
operation; no command writes it.

```toml
version = 1

[[signer]]
who = "agent/worker-17"
format = "ssh"
key = "ssh-ed25519 AAAA…"

[[target]]
ref = ["main", "release/*"]
land = "lander"
intake = true
```

- **Names** are store ref names. A pattern is an exact name, `*` for one segment without `/`,
  or a trailing `**` for every depth below.
- **`[[signer]]`** names the lander's identity (`who`), key format (`ssh` or `openpgp`) and
  public key. Use `ssh-keygen` for SSH or `gpg` for OpenPGP.
- **`[[target]]`** lists the refs a rule covers. With `land = "lander"` the caller
  signs the land. By default `intake = true` checks incoming signatures too.
  With intake off, a direct writer still cannot bypass a required signed land.
  An undo may take a ref back to a previous head with intake off.

| The file | What happens |
| --- | --- |
| Missing | Lands and other writes go on as without signing. |
| Not TOML, an unknown key, `version` other than 1, a bad pattern | `E_POLICY_DENIED`, `details.reason` `signing_file_invalid`, with the line. Every land is refused. |

## What a land does

`swarmops land` onto a ref a target names:

1. Checks the lander's identity against the file. A key the file does not list for the lander
   is `E_POLICY_DENIED`, `details.reason` `signer_not_listed`, before any tool runs.
2. Runs the signing tool (`ssh-keygen` or `gpg`) outside
   the writer lock, so a concurrent land and commit go on meanwhile.
3. Writes the landed changeset with a `gpgsig` header, `git.oid` and `lander` metadata.
4. Moves the ref to the signed changeset.

If the ref moved while the tool ran, the land merges again onto the new head and signs again;
`attempts` counts the tries and `relocated` stays false.

A tool that fails, prints no signature, or prints one of another key or over other bytes
refuses the land: `E_POLICY_DENIED`, `details.reason` `signing_failed`. Nothing is written:
the journal holds no new frame and the ref stays where it was. Run the land again.

## Remote operations

Run the land locally where the signing tool and key are available. A native served land
cannot use the caller's local private key and refuses a land that requires the lander's
signature with `E_POLICY_DENIED` and reason `signed_land_not_served`. Ordinary fetch
writes tags and tracking refs outside the scope of these rules. A target pattern cannot
start with `tags`, `remote`, `*` or `**`. [Serve over ssh](serve-over-ssh.md) describes the separate access rules.

## Try a signed land

Use Bash with `jq` and OpenSSH. This example creates a disposable key and store in a
temporary directory. It shows the signature on the new head before removing the directory.

```bash
set -euo pipefail
d=$(mktemp -d)
trap 'rm -rf -- "$d"' EXIT
chmod g-s "$d"
export TMPDIR="$d"
s=swarmops
store=$d/store
actor=agent/roadmap-smoke
"$s" init "$store" >/dev/null
printf '%s\n' '[{"path":"first.txt","op":"put","content":{"inline":"initial"}}]' >"$d/first.json"
base=$("$s" --repo "$store" --as "$actor" commit -m initial --changes "$d/first.json" | jq -er '.result.changeset')
"$s" --repo "$store" --as "$actor" ref set main "$base" --create >/dev/null
ssh-keygen -q -t ed25519 -N '' -f "$d/key"
export SWARMOPS_SSH_KEYGEN="$(command -v ssh-keygen)"
pub=$(cut -d ' ' -f 1,2 "$d/key.pub")
cat > "$store/signing.toml" <<EOF
version = 1
[[signer]]
who = "$actor"
format = "ssh"
key = "$pub"
[[target]]
ref = ["main"]
land = "lander"
EOF
printf '%s\n' '[{"path":"child.txt","op":"put","content":{"inline":"changed"}}]' >"$d/child.json"
child=$("$s" --repo "$store" --as "$actor" commit --parent "$base" -m child --changes "$d/child.json" | jq -er '.result.changeset')
SWARMOPS_SIGNING_KEY="$d/key" "$s" --repo "$store" --as "$actor" land "$child" | jq -e '.ok'
"$s" --repo "$store" show main --signed | jq -e 'select(.ok) | .result.signed | select(.status == "good")'
```

The example signs as the lander. Store signing is planned. The signed land and signed
queue crash tests cover two cases. Full power-loss and process-kill coverage remains open.

## Next

**Next:** [Serve over HTTP](serve-over-http.md): the same store over HTTPS, with the same access
file.

- [Verify and repair](verify-and-repair.md): check a store and act on what the check finds.

# Release signing (owner steps)

`ragflow-claude-mcp update` installs a download only when it is signed. Two
signatures, made with the same Ed25519 key, protect every release:

| What | Signature |
| --- | --- |
| each archive `ragflow-claude-mcp-<version>-<target>.zip` or `.tar.gz` | a zipsign signature stored inside the archive, with the published file name as its context |
| `SHA256SUMS`, written after the archives are signed and covering every other asset | a detached `SHA256SUMS.sig` in the zipsign format, with `SHA256SUMS` as its context |

The private key lives only in the GitHub `release` environment of the
repository. The public key is compiled into the binary (`src/setup/release_keys.rs`),
and `update` refuses any download that neither of the built-in keys has signed.
The publisher refuses to publish with a key that is not built in.

The pinned signing tool is `zipsign` 0.3.0.

## What may be shared, and what may not

| May be shared | Must stay private |
| --- | --- |
| `release.pub` and the line of `0xNN` bytes printed in step 3 | `release.key`, the key file |
| the signatures, `SHA256SUMS.sig` | the base64 text of the key file, the value of the secret |
| the name of the secret | anything that prints them, such as a transcript of a shell |

Never paste a real private key into an issue, a commit, a chat or a log. The
commands below print names and sizes only.

## 1. Generate the key pair (once, on your own machine)

The commands are PowerShell, in `pwsh` on Linux and macOS.

```powershell
cargo install zipsign --version "=0.3.0" --locked
zipsign --version        # must print: zipsign 0.3.0
New-Item -ItemType Directory -Force $HOME\ragflow-mcp-release-key | Out-Null
zipsign gen-key $HOME\ragflow-mcp-release-key\release.key $HOME\ragflow-mcp-release-key\release.pub
```

`cargo install` puts `zipsign` into the `bin` folder of your cargo home; that
folder must be on `PATH`.

`release.key` is the 64-byte private key file and `release.pub` is the 32-byte
public key. `zipsign gen-key` refuses to overwrite a file that exists, so
running the line twice is safe. Back `release.key` up in a password manager or
offline: without it, no later release can be signed in a way that the binaries
already installed accept.

To confirm the pair, derive the public key again; the two public key files must
be identical:

```powershell
zipsign gen-key --extract --force $HOME\ragflow-mcp-release-key\release.key $HOME\ragflow-mcp-release-key\check.pub
(Get-FileHash $HOME\ragflow-mcp-release-key\release.pub).Hash -eq (Get-FileHash $HOME\ragflow-mcp-release-key\check.pub).Hash   # True
```

## 2. Store the private key as the `release` environment secret

Create the environment with you as its required reviewer:

```powershell
$repo = 'norandom/ragflow-mcp'
$reviewer = gh api user --jq '.id'
'{"reviewers":[{"type":"User","id":' + $reviewer + '}],"deployment_branch_policy":null}' |
  gh api --method PUT "repos/$repo/environments/release" --input -
```

Store the key. The value goes from the file to `gh` and is never printed:

```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes("$HOME\ragflow-mcp-release-key\release.key")) |
  gh secret set RAGFLOW_MCP_RELEASE_SIGNING_KEY --env release --repo $repo
```

In the browser it is the same: Repository, Settings, Environments, New
environment `release`, tick Required reviewers and add yourself, then
Environment secrets, Add secret `RAGFLOW_MCP_RELEASE_SIGNING_KEY` with the
base64 text of `release.key`.

Add the secret to the `release` environment only. A repository secret or an
organization secret would be readable by any workflow.

Confirm that the secret exists. Names are listed, never values:

```powershell
gh secret list --env release --repo $repo
```

## 3. Hand the public key over

Print the public key as one line for `src/setup/release_keys.rs`:

```powershell
$b = [IO.File]::ReadAllBytes("$HOME\ragflow-mcp-release-key\release.pub")
if ($b.Length -ne 32) { throw 'unexpected public key size' }
'    [' + (($b | ForEach-Object { '0x' + $_.ToString('x2') }) -join ', ') + '],'
```

The line is public. Paste it into the session that implements the release
signing, or into `src/setup/release_keys.rs` once that file exists, inside
`RELEASE_PUBLIC_KEYS`:

```rust
pub const RELEASE_PUBLIC_KEYS: &[[u8; 32]] = &[
    [0x00, /* the 32 bytes of your public key, in the 0xNN form */ 0x00],
];
```

Keep the `0xNN` form: the publisher reads the list in this form to refuse a
signing key that is not built in.

A binary that carries the public key verifies a signed release. The first
signed release is 0.4.0, and its binary carries the key, so every `update` from
there on is checked.

Then delete the copies of `release.key` that you do not need.

## 4. Publishing

Since task 6.1 of the spec `agent-setup`, the release workflow signs the
assets. Without the secret, or with a key whose public key is not in
`src/setup/release_keys.rs`, the workflow refuses before anything is
published: a tag pushed before step 3 above is done creates no release.
Push a stable tag `vMAJOR.MINOR.PATCH` as before. The job `Sign and
publish the release` runs in the `release` environment and waits for its
approval. It then:

1. requires a successful run of the tests of the main branch for the
   commit of the tag, and a successful end-to-end run of the install when
   that workflow has run for the commit;
2. installs `zipsign` 0.3.0, and refuses a signing key whose public key is not
   in `src/setup/release_keys.rs` and a binary built with the throwaway key of
   the tests;
3. signs each archive in place, with its published file name as the context;
4. renders `install.ps1` and `install.sh` with the SHA-256 of the signed
   archives;
5. writes `SHA256SUMS` and signs it as `SHA256SUMS.sig`;
6. verifies every signature back and publishes.

To check a release by hand, download the four assets of your platform's archive
and run, with the public key of the repository:

```powershell
zipsign verify separate --context SHA256SUMS SHA256SUMS SHA256SUMS.sig release.pub   # prints OK
zipsign verify zip --context ragflow-claude-mcp-<version>-x86_64-pc-windows-msvc.zip ragflow-claude-mcp-<version>-x86_64-pc-windows-msvc.zip release.pub
```

For a `.tar.gz`, the command is `zipsign verify tar`. The context is part of
what is signed: sign and verify with the same context, which is why every
command above names it.

## 5. Rotate the key

1. Generate a new pair as in step 1, in another folder.
2. Add the new public key to `RELEASE_PUBLIC_KEYS` next to the old one, and
   publish a release signed with the old key, so that the binaries already
   installed learn the new key.
3. Replace the secret with the base64 text of the new key file, as in step 2.
   Releases are signed with the new key from then on.
4. Remove the old public key in a later release, once the users have moved on.
5. If the old key may be compromised, skip step 2: publish a binary with the
   new key only, have the users install it from the release page, and remove
   the old public key at once.

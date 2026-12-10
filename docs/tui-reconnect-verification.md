# Packaged Rex TUI reconnect verification

The packaged TUI kept the selected second session, second tab and right pane through a temporary HTTPS outage. After the connection resumed, fresh input reached the same shell. The attempted paste during the outage was refused and never ran.

## Build and fixture

- Tested source revision `427e18a899adff46c940894ba7281155e4932df5`, with `68320f8` in its history. The evidence commit adds this record to the tested revision.
- Built the matched Linux `x86_64-unknown-linux-gnu` release pair with Rust 1.96.1, Zig 0.17.1 and the locked root and TUI Cargo manifests. The staging script put the launcher and backend in the same directory.
- Disposable Rex fixture `0.1.0-preview.22`, commit `a086db17db8d464627c77e3bb0be6d462668b0ac`, API revision 19. The harness started a private Rex server, loopback TLS relay and isolated TUI profile.

| Staged executable | SHA-256 |
| --- | --- |
| `rex-tui` 0.1.3 | `6337ebc839a278aed808fc8bea8f44d9e4772b1108f9b121d639952b0612d64a` |
| `rex-qt-backend` | `b3e422cc89b06ed2d4bfe9717434e1ba38f78f195ad9b4269c2a2d1516cf9675` |

## Reproduce

From the tested checkout, set `REX_BIN` to the absolute path of the fixture executable. On Linux with an active leasehold daemon and the repository's pinned mise tools available, run:

```bash
set -eu
: "${REX_BIN:?Set REX_BIN to the absolute Rex fixture executable path}"
export REX_BIN
git merge-base --is-ancestor 68320f8 HEAD
git rev-parse HEAD
"$REX_BIN" version
reconnect_base="$HOME/.cache/rex-tui-reconnect"
mkdir -p "$reconnect_base"
reconnect_run=$(mktemp -d "$reconnect_base/run.XXXXXXXX")
mkdir "$reconnect_run/fixture-tmp"
export TMPDIR="$reconnect_run/fixture-tmp"
export CARGO_BUILD_JOBS=3
leasehold hold --if-unavailable fail --weight 3 --memory 8g --threads 3 -- \
  nice -n 10 mise exec -- python3 scripts/stage-tui-pair.py --output "$reconnect_run/pair"
python3 -B scripts/tui-paste-private.py "$reconnect_run/pair/rex-tui" --reconnect
```

## Observed result

Staging and the private smoke each exited with status 0. The smoke observed this target throughout the outage and through the fresh input acknowledgement.

| Target | Fixture ID |
| --- | --- |
| Host | `host-1` |
| Session | `session:01a2604f-2893-7a65-9413-6f6799acbcbe` |
| Tab | `window:01a2604f-29c2-7a07-96c2-01d7049fbe1d` |
| Focused pane | `block:01a2604f-2ae9-7b09-a7ae-997879dce1c9` |

The ready preflight ran at epoch 1. The relay cut five established streams. The TUI displayed the outage and refused the paste, and the fixture confirmed the server inventory matched the preflight inventory during the cut. Control and terminal data became ready on epoch 2 with `Live · stream resumed`. The original target became ready without manual selection, and the server inventory still matched the preflight inventory.

The exact marker list was `BASE_<nonce> right` followed by `FRESH_<nonce> right`. Each appeared once, and the `PAUSED_<nonce>` command left no marker from any fixture shell. The TUI exited successfully and restored the PTY settings.

```text
Cut 5 streams. The TUI showed the outage and refused the paused paste; the upstream Rex inventory survived.
Control and terminal data became ready on epoch 2 (Live · stream resumed).
HTTPS reconnect kept every target, preserved inventory and accepted only fresh input.
```

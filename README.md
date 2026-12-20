# crownos-visual-context-engine

A memory of the user's own work, built on their own machine from what is on screen: which window
had focus, on which document, for how long, with how much typing, and later what the text said.
Nothing leaves the machine; nothing is stored unencrypted; the user can pause it, exclude apps,
and forget any stretch of time.

The design is in [`docs/`](docs/README.md): research, architecture, memory model, inference,
privacy, performance, API and the phased plan. This README is the map of the code.

| Crate | Phase | What it is |
| --- | --- | --- |
| `crates/context-core` | 1 | Observations, windows, segments, episodes, ids, time |
| `crates/context-protocol` | 1 | The `crownos-visual-context` crownos-ipc contract |
| `crates/context-policy` | 1 | `visual_context.ron`, the observe/metadata/drop gate, secret detectors |
| `crates/context-collect` | 1 | The compositor bridge (`crownos_context_v1`), the AT-SPI text reader, window table, app resolution |
| `crates/context-store` | 5 | SQLCipher store: events, segments, episodes, FTS5, forget with cascade |
| `crates/context-engine` | 4 | Heartbeat merge, segmenter, correlator, classifier, working memory |
| `crates/context-capture` | 2 | Capture triggers, frame processing, OCR and captions |
| `crates/context-infer` | 3 | Task API, capability traits, `models/registry.ron` and the router |
| `crates/context-infer-ort` | 3 | ONNX Runtime backend: PP-OCR and text embeddings |
| `crates/context-infer-llama` | 3 | llama.cpp backend through `llama-server` child processes: generation with images and JSON schemas, GGUF embeddings |
| `crates/context-infer-http` | 3 | OpenAI-compatible client for servers on this machine, the LAN or a cloud |
| `crates/context-shm` | 3 | Sealed read-only memfds for images |
| `crates/crown-context-inferd` | 3 | The model worker (`crownos-visual-context-infer`) |
| `crates/crown-contextd` | 1–5 | The daemon |
| `crates/crown-context` | 1–5 | The CLI: `status`, `tail`, `timeline`, `search`, `forget`, `pause`, `predict`, `pack`, and `shell-hook` for the shell hook |
| `crates/context-semantic` | 6 | Entities and facts learned from closed segments by deterministic rules |
| `crates/context-predict` | 6 | The action vocabulary's next-action model (ppm-mix), procedure mining and its evaluator |
| `crates/context-vectors` | 7 | Bit and int8 vector codes, the Hamming scan with int8 rescoring, and rank fusion |
| `crates/crown-context-browser` | 9 | The native messaging host of the CrownOS browser extension (`browser-extension/`) |
| `eval` | 0 | Synthetic traces of a working day, from a seed |

```sh
cargo test --workspace
cargo run -p context-eval -- generate --scenario short --out /tmp/day.json
cargo run -p crown-contextd -- --replay /tmp/day.json --speed 600 --state-dir /tmp/context-state
crown-context tail                 # context changes and closed segments as they happen
crown-context timeline --episodes  # today, grouped
crown-context search damage tracker
crown-context forget --last-minutes 15
```

On a live desktop the daemon binds `crownos_context_v1`, which crownpositor shows only to the
executables listed in `~/.config/crownos/agents.ron` (`trusted_executables`); a development build
has to add its own path there. Observation is off until `enabled: true` is set in
`~/.config/crownos/visual_context.ron`; a replay ignores that switch.

Sibling CrownOS repositories are path dependencies one directory up.

## Building

The build does not compile llama.cpp or ONNX Runtime. ONNX Runtime is not linked:
`crown-context-inferd` loads `/usr/lib/libonnxruntime.so` (or `$ORT_DYLIB_PATH`) at run time.

For llama.cpp, `crown-context-inferd` starts one `llama-server` process of the Arch
`llama-cpp` package for each model that it loads. The server listens on a UNIX socket in a
private directory and stops when the model unloads. `setpriv --pdeathsig KILL` (util-linux)
starts it, so it also stops when inferd stops. The ggml device modules are separate packages:
`ggml-vulkan`, `ggml-cuda` and `ggml-hip`. llama-server loads the modules that are installed.
To use a different server, set `--llama-server <path>` or `CROWN_CONTEXT_LLAMA_SERVER`.


### Private history (experimental)

Keep the packaged service stopped during this test. Use a fresh, absolute state
directory with mode 0700. Enable visual context and grant the engine scope.
Run `crown-contextd --initialize-private-history --state-dir /absolute/path`
once in an unlocked Wayland session. Enter a unique passphrase in the local
Zenity dialog twice. Use at least 12 bytes. **If you lose the passphrase, you
lose the history.** The service needs SQLCipher, setpriv and Zenity.

Use `--private-history` with the same directory for each subsequent session.
Locking the session, losing the engine grant or disconnecting the compositor
ends the process. SQLCipher recovers the WAL at the next unlock. The service
never imports legacy data during normal startup.
Use `--on-demand` for access without history. These options are mutually
exclusive. The default service still uses the legacy store when enabled.

### Move legacy history to private storage

This operation is optional. To leave old files closed, use `--on-demand`.
Stop the history daemon and all database clients first. Do not run older builds
during or after the transfer. Use an absolute, owner-only directory (mode 0700)
with its original database and key. Allow room for a second database and a
rollback journal. In an unlocked session with an engine grant, run

```sh
crown-contextd --migrate-private-history --state-dir /absolute/path
```

Enter the new passphrase twice in the local dialog. The command checkpoints
the legacy WAL and copies the database under an exclusive lock. It changes
the key on the copy, reopens it with the passphrase, compares table counts
and checks integrity. It does not start collection or serve queries.

**Leave closed** keeps the original database and key. **Remove legacy copy**
authorizes their removal after verification. This cannot erase backups or
guarantee physical erasure. If the command stops before completion, keep
`.migrating-v1` intact. Repeat the same command with the same passphrase.
Before approval, a retry builds a new copy and asks again. After approval,
a retry verifies the copy before it finishes the move. If another client
recreates the legacy database after retirement, recovery stops. Keep both
copies and the key intact. Stop all clients before you inspect the conflict.
Normal opens stay blocked during recovery. A successful transfer leaves
`private-v1` closed. Use `--private-history` for the next session.

### On-demand user service

For focused terminal access, use `crown-contextd-on-demand.service` in an
unlocked graphical session. Enable only one context service. The on-demand
unit conflicts with the history daemon and the inference worker. It owns the
same API socket. It has no storage directory and starts no model worker.
Give the approved executable Metadata and Text access. Keep the secrets
vault unlocked. A missing grant, unsupported terminal or unavailable
accessibility tree prevents the read. Stop the service to close the API.

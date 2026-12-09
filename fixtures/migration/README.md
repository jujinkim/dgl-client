# Shared compatibility fixtures

The Rust core and JVM reference tests read the same UTF-8 JSON expectations.
Use synthetic data, Unicode text and lowercase hex for bytes. Keep expected values
independent of the implementation. Document intentional compatibility changes and
advance the contract version for incompatible changes.

## Protocol, input and storage

[contract-v1.json](contract-v1.json) contains 127 cases.

| Section | What the tests check |
|---|---|
| `protocol` | Feed each wire stream split at every byte boundary and one byte at a time, then finish. Match the events in order. An error may occur during feed or finish. A failed feed must reject subsequent input. |
| `escapes` | Decode capture and live octal escapes using their respective rules. |
| `commands` | Construct a typed command from `op` and its arguments. Compare both the control wire and the shell command text without executing them. |
| `keys`, `input` | Check serialized key names and bytes, explicit Enter, newline conversion, empty input and the inclusive 65,536-byte limit. The fixture's `repeat` field represents repeated input text for boundary cases. |
| `settings` | Read the source with unknown keys ignored. Compare the encoded tree including defaults, then save and reload. Invalid settings must leave the original bytes intact. |
| `state` | Decode tmux q-escaped field boundaries and typed session, window and pane IDs. |

When a setting gains a default, retain old source objects so the tests still
exercise missing fields. Update the expected output to include the default.
Keep explicit user choices, including the order of shortcuts and an empty list,
through a save and reload. The fixture records the default values and key bytes.

## Session hierarchy

[hierarchy-v1.json](hierarchy-v1.json) supplies the long titles, control characters
and remote tree used by the desktop UI tests. The `remote` object is the input
to those tests. The label examples in `expected` describe the earlier UI.

[hierarchy-v2.json](hierarchy-v2.json) defines the compact and expanded tree shared
by Rust and Kotlin. It covers single and multiple branches, empty titles, duplicate
names, stable target IDs, visible depths and child arrows.

## Running the checks

From the repository root, run the Rust contract tests and the JVM suite, then check
the JVM result inventory. The [development guide](../../docs/DEVELOPMENT.md) lists
the required toolchains and expected skips.

```sh
cargo test --locked -p dgl-core --test contract
./gradlew :app:desktopTest
python3 scripts/verify_test_results.py --mode linux --output artifacts/jvm-tests.json
```

The [validation guide](../../docs/VALIDATION.md) covers separate checks for live
SSH, renderer behavior, GUI and IME. The [performance guide](../../docs/PERFORMANCE.md)
explains the optional measurements defined in `performance-v1.json` and
`environments-v1.json`.

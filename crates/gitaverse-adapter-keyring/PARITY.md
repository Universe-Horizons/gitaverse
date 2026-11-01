# gitaverse-adapter-keyring parity

Rust-only (no TypeScript package): `SecretStorePort` over the operating system's keychain for the Anthropic API key (step S3 of the change-analysis plan, ADR-0007). It has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `KeyringSecretStore::new` | the platform's keychain: Secret Service over the pure-Rust zbus stack on Linux, Keychain on macOS, Credential Manager on Windows; no keychain elsewhere; no I/O at construction | `src/tests.rs` (`construction_does_no_io...`) |
| `KeyringSecretStore::with_builder` | a store over an injected keyring credential builder (tests: keyring's mock); the process-global builder is never set | `src/tests.rs` |
| `get`, `set`, `delete`, `backend` | blocking keychain calls on the `blocking` pool; one lazy probe (a read of a probe entry) decides `Keychain { name }` or `Unavailable { reason }`; without a keychain every call is `Unsupported` and nothing is stored, never in plain text | `src/tests.rs`: round trip, delete of a missing entry, a failing builder |

Not tested in this build: the macOS and Windows backends (enabled per target, compiled by the cross checks only). keyring 3.6.3 is pinned exactly: the builder API (`CredentialBuilderApi`) is what the adapter injects.

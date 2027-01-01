# Contributing

## Setup

1. Install [Rust](https://rustup.rs). The version comes from `rust-toolchain.toml`.
2. Install the checking tools listed in [docs/testing.md](docs/testing.md).
3. Run `./scripts/check.sh`. It should pass before you change anything.

The project builds on macOS and Linux. Latency figures count only when measured on Linux.

## Making a change

1. Create a branch.
2. Write the change and its tests together. [docs/testing.md](docs/testing.md) explains which kind of test to write.
3. Run `./scripts/check.sh`.
4. Update the docs the change affects.
5. Open a pull request that says what changed and how you checked it.

## Commits

One idea per commit, in this form:

```
feat: add price levels to the order book
```

| Prefix | Use it for |
|---|---|
| `feat` | New behaviour |
| `fix` | A bug fix, with its test |
| `perf` | Faster, with before and after numbers |
| `refactor` | Same behaviour, better structure |
| `test`, `docs`, `ci`, `chore` | What they say |

## Licence

Contributions are dual licensed under MIT and Apache 2.0, like the rest of the project.

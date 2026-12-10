# blackbox

[![CI](https://github.com/265866/blackbox/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/265866/blackbox/actions/workflows/ci.yml?query=branch%3Amain)
[![Latest release](https://img.shields.io/github/v/release/265866/blackbox)](https://github.com/265866/blackbox/releases/latest)

Records hardware sensors and Windows crash evidence in the background, so you can see what happened
before a crash, freeze or sudden shutdown.

> **To write:** the opening, in a paragraph or two that start from the sentence above. A stranger
> reads it to decide whether this is for them, so say, with every claim checked against the code
> and every value, such as an interval, a port or a path, copied from it rather than from memory:
>
> - if it's mainly one owner's configuration that a program acts on, say so, since its honest Quick
>   start is then how a change is made here;
> - who it's for, and what it does for them, in their words rather than the code's;
> - how it differs from what they'd use instead, named, or by kind when you can't vouch for the
>   comparison;
> - its limits: what it doesn't do, and what it never sends, stores or shows;
> - if it spends money, such as on paid API calls, say what on, and whether the Quick start can
>   spend it by accident;
> - what it contacts, and what it does, with no key, credentials or login.

> **To write:** the features, as a list: a bullet for each thing a person can do with it, most
> important first. One suggestion, not a rule: a bold lead, a sentence, and a link to the page or
> section that says more. Write the list this project needs.
>
> Its service: a bullet for what it serves or produces in the background.

> **To write:** the sample: the one command that best shows the main promise, and its real
> output, in a fenced code block. Run it on invented input, and trim long output, but don't edit
> what's left.

## Quick start

> **To write:** the shortest path from nothing to something the reader can see work, as numbered
> steps with commands to copy, starting with what the reader needs, every tool the commands call
> included, such as curl or jq. Say how to remove it, after the last step or in its own section.
> Depth, such as every option or platform, goes on a page under `docs/`, with an entry under
> Documentation. When what the reader needs, or where its files live and how to remove it, runs past
> a few lines, give it a section of its own between Quick start and Documentation, such as
> `## Requirements`, and add it to `readme_sections` in `Cargo.toml`.
> For this command-line tool, cover:
>
> - the install forms, and the shell the commands are for;
> - what it needs first, such as a token or a config file, and where that lives;
> - whether it's signed, and the warning a user sees if not;
> - output for scripts, such as exit codes or JSON, if a page doesn't cover it;
> - its service: how to start it in the background, and how to check that it runs;
> - how a new user gets a database or other state the program won't create itself;
> - the last step: the first command, and what it prints.
>
> [Install](docs/install.md) lists each release's files and how to build from source, and
> [Verify a release](docs/verifying-releases.md) checks a download. Link them; don't repeat them.

## Documentation

- [Install](docs/install.md): each release's files, and installing one or building from source.
- [Verify a release](docs/verifying-releases.md): check that a download came from this repository.
- [Design](docs/design.md): the goals, the architecture, and the decisions behind them.
- [Stability](docs/stability.md): what a release can change, and what to read before you upgrade.
- [Contributing](CONTRIBUTING.md): set up, run the checks, and send a change.
- [Security policy](SECURITY.md): how to report a vulnerability.
- [Changelog](CHANGELOG.md): what changed in each release.

## License

Released under either the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at
your option.

Each release archive holds `THIRD-PARTY-LICENSES.html`, the licenses of the crates it is built
with.

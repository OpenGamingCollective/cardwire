# Contributing

Welcome to Cardwire !
Thank you for taking the time to contribute to this project.

## LLM Policy

All types of LLMs and AIs fall under this policy, including coding agent, AI assistant like OpenClaw or Hermes, and others.

### On GitHub

Do not use LLMs to write issues, PR descriptions, comments, discussions and etc...

They must all be human-written, i wish to talk to an human and not a meat proxy.

LLM may be used to help translate their writing into English.

If you still wish to include LLM-generated output in an issue, please use the designated field.

### On the codebase

Contributors should understand the project's purpose, goals, codebase, and the code they submit.

Accordingly, LLM assistance is permitted for limited tasks such as:

- Searching the web or documentation
- Assisting with boilerplate code
- Debugging an issue
- Reviewing your code
- Asking questions to deepen your understanding of the codebase or a programming concept

This list is not exhaustive, keep in mind that the only usage that is banned is:

Fully/Mostly LLM written PRs

If you do not know how to program in Rust (and do not wish to learn), please just open an issue or contact a maintainer.

You won't have to waste tokens on code you do not understand, and us maintainers won't waste time on unmaintainable code.

## Issue

Please follow the [template](.github/ISSUE_TEMPLATE/bug_report.yml)

Any LLM output goes into the LLM output field, this is easier for me, as LLM can spit wrong informations.

## Pull Requests

### Development Setup

[link to cardwire's doc](./docs/development/build-dev.md)

### Before beginning

A quick rule to save everyone time :

- Bug fix for a reported issue? Go ahead and open a PR.
- New feature ? whether it was requested in Github Issues or not, please discuss it with me
  first before opening a PR.

I am available on :

- Github
- Discord (OGC discord, preferred)
- Matrix
- Mail

### Commit standards

Follow Conventional Commits format for commit titles (eg: fix(cardwired): remove unwrap in gpu_unblock())

### CI

CIs must pass before merging, this includes:

- Rust Lint (Clippy)
- Rust Test
- Rust Format
- Nix VM 2 GPUs (Laptop conf)
- Nix VM 3 GPUs
- Nix VM 15 GPUs

If none of these CIs passes, the PR won't be merged

### Submitting the PR

Please follow the PR template, it was made for a reason.
Any PR that does not follow the template may be rejected

## Code of conduct

Be kind to others

[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./CONTRIBUTING.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./docs/ko/CONTRIBUTING.md)

# Contributing to Lattice AI

[First 30 minutes for developers](docs/MINIMAL_MENTAL_MODEL.md)

Start with the [Developer Quick Start](README.md#developer-quick-start), then use the [development guide](docs/DEVELOPMENT.md) to run Web Studio and choose the checks for your change.

## Pull Request Guidelines

1. Create a new branch from `main`: `git checkout -b feat/my-feature`
2. Prefix commit messages with `feat:`, `fix:`, `docs:`, `chore:`, etc.
3. Briefly explain what changed and why in the PR title and description
4. Add tests whenever possible
5. Verify that `LTCAI doctor` passes

## Code Style

- Use Python 3.11+ syntax
- Include `from __future__ import annotations` at the top of Python modules
- Type annotations are recommended
- Never write comments of any kind in source code (including docstrings, JSDoc, and linter/type-checker suppressions). Always fix the underlying code instead.
- Do not commit local runtime state (`.ltcai/`, `.ltcai-brain/`, logs, session files)

## Architecture Overview

See the [system and code map](ARCHITECTURE.md#where-to-change-code).

## Reporting Security Vulnerabilities

Please report vulnerabilities privately via [SECURITY.md](SECURITY.md) instead of opening a public issue.

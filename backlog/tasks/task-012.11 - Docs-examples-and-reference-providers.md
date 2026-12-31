---
id: TASK-012.11
title: Docs, examples and reference providers
status: Done
assignee: []
created_date: '2026-12-29T20:58:48Z'
updated_date: '2026-12-31T05:03:04Z'
labels:
  - core
  - docs
dependencies:
  - TASK-012.08
  - TASK-012.09
modified_files:
  - README.md
  - examples/five_words.luau
  - examples/lasso_screenshot.luau
  - providers/README.md
  - providers/openai/pyproject.toml
  - providers/openai/src/handos_provider_openai/__init__.py
  - providers/openai/src/handos_provider_openai/__main__.py
  - providers/openai/src/handos_provider_openai/client.py
  - providers/openai/src/handos_provider_openai/jsonish.py
  - providers/openai/src/handos_provider_openai/methods.py
  - providers/openai/src/handos_provider_openai/rpc.py
  - providers/openai/src/handos_provider_openai/transport.py
  - providers/openai/tests/conftest.py
  - providers/openai/tests/test_complete.py
  - providers/openai/tests/test_copies.py
  - providers/openai/tests/test_protocol.py
  - providers/openai/tests/test_transcribe.py
  - providers/openai/uv.lock
  - providers/whisper/pyproject.toml
  - providers/whisper/src/handos_provider_whisper/__init__.py
  - providers/whisper/src/handos_provider_whisper/__main__.py
  - providers/whisper/src/handos_provider_whisper/audio.py
  - providers/whisper/src/handos_provider_whisper/engine.py
  - providers/whisper/src/handos_provider_whisper/rpc.py
  - providers/whisper/src/handos_provider_whisper/transport.py
  - providers/whisper/tests/conftest.py
  - providers/whisper/tests/test_audio.py
  - providers/whisper/tests/test_server.py
  - providers/whisper/tests/test_whisper_cli.py
  - providers/whisper/uv.lock
parent_task_id: TASK-012
type: docs
ordinal: 23000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The user tests this on a laptop at the end of the session and other people should be able to write their first gesture without reading Rust.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 A getting-started guide, an API reference and the worked examples are in the repo
- [x] #2 Reference providers for whisper.cpp and an OpenAI-compatible endpoint speak the documented protocol and have tests
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: README.md (install, gestures, scripts, providers, packages), `handos api`, examples/. Every example of the reference is compiled in every_example_can_be_pasted_into_a_script.
- #2: 65 tests for providers/openai and 51 for providers/whisper, against stand-in servers and a stand-in whisper.cpp.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
A guide, a reference that the program prints itself, three examples and two providers. No provider was run against a real model.
<!-- SECTION:FINAL_SUMMARY:END -->

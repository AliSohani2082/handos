---
id: TASK-015
title: A film beside every script in the documentation
status: Done
assignee:
  - '@claude'
created_date: '2026-12-31T17:46:28Z'
updated_date: '2026-12-31T19:22:16Z'
labels:
  - docs
dependencies:
  - TASK-014
modified_files:
  - .github/workflows/ci.yml
  - CONTRIBUTING.md
  - README.md
  - crates/handos-host/src/scenario.rs
  - crates/handos-host/src/stand_in.rs
  - crates/handos-script/src/runtime.rs
  - crates/handos/src/cli.rs
  - crates/handos/src/main.rs
  - crates/handos/src/render_cmd.rs
  - website/STYLE.md
  - website/astro.config.mjs
  - website/package.json
  - website/scripts/check-snippets.mjs
  - website/scripts/make-films.mjs
  - website/src/components/MarkdownContent.astro
  - website/src/content/docs/extend/write-a-package.md
  - website/src/content/docs/extend/write-a-provider.md
  - website/src/content/docs/index.mdx
  - website/src/content/docs/reference/commands.md
  - website/src/content/docs/scripting/canvas.md
  - website/src/content/docs/scripting/desktop.md
  - website/src/content/docs/scripting/first-script.md
  - website/src/content/docs/scripting/flows.md
  - website/src/content/docs/scripting/handlers-and-modes.md
  - website/src/content/docs/scripting/hands-and-signals.md
  - website/src/content/docs/scripting/picking-up.md
  - website/src/content/docs/scripting/services.md
  - website/src/content/docs/scripting/sound-and-voice.md
  - website/src/content/docs/scripting/standard-library.md
  - website/src/content/docs/scripting/triggers.md
  - website/src/content/docs/use/providers.md
  - website/src/markdown/example.mjs
  - website/src/markdown/snippets.mjs
  - website/src/scripts/films.ts
  - website/src/styles/custom.css
  - website/films
  - website/public/films
  - website/src/films
ordinal: 26000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The scripts in the documentation are only text. Whoever reads one has to install handOs and own a webcam to find out what it does, and gestures are hard to describe in words. The user asked for a block that plays a film of the script in action beside every Luau snippet.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Every Luau snippet in the pages stands in a block with a film of that very script, beside it where the screen is wide enough and below it otherwise
- [x] #2 The build fails for a snippet without a film and for a film made from other code than the page shows
- [x] #3 All films can be made again with one command, without a camera or a desktop
- [x] #4 What cannot be seen in the picture (keys, clicks, log lines, sounds) can be read beside the film, also without playing it
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. handos trace render: a desktop of another height, so that text can be read in a small film; prepared answers for HTTP; a stand-in microphone that hears something.
2. An example block for Markdown (a mdast plugin), its styles and a player script.
3. A choreography for every snippet in website/films/, and a script that renders them from the code in the pages.
4. Look at every film and its list of events, then at the pages in a browser.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
34 films for 35 blocks (the package example shows a module and its use in one film), 2.6 MB. Clippy, rustfmt and the tests of handos, handos-host and handos-script pass. 43 snippets checked with luau-lsp, 0 failed. Changing one word in a script makes the build fail with the name of the film. Looked at in headless Chromium at 1280, 1440, 1700 and 390 px, light and dark: side by side or stacked, playing, no overflow, no console errors. Not tried: Safari and Firefox. The new CI step has not run on GitHub yet.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Every Luau script in the documentation stands beside a film of that very script, performed by animated hands and rendered by handos trace render, with a list of what happens at which moment. npm run films makes them; the build and CI refuse a script without its own film.
<!-- SECTION:FINAL_SUMMARY:END -->

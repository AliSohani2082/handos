---
id: TASK-014
title: User documentation site with Astro and Starlight
status: Done
assignee:
  - '@claude'
created_date: '2026-12-31T12:16:19Z'
updated_date: '2026-12-31T13:35:34Z'
labels:
  - docs
dependencies: []
modified_files:
  - .github/workflows/ci.yml
  - CONTRIBUTING.md
  - README.md
  - website/.gitignore
  - website/STYLE.md
  - website/astro.config.mjs
  - website/package-lock.json
  - website/package.json
  - website/public/air-strings.jpg
  - website/public/air-strings.mp4
  - website/public/favicon.svg
  - website/public/five-words.jpg
  - website/public/five-words.mp4
  - website/public/pointer.jpg
  - website/public/pointer.mp4
  - website/scripts/check-snippets.mjs
  - website/src/components/Api.astro
  - website/src/content.config.ts
  - website/src/content/docs/extend/write-a-package.md
  - website/src/content/docs/extend/write-a-provider.md
  - website/src/content/docs/index.mdx
  - website/src/content/docs/reference/api.mdx
  - website/src/content/docs/reference/capabilities.md
  - website/src/content/docs/reference/commands.md
  - website/src/content/docs/reference/files.md
  - website/src/content/docs/reference/settings.md
  - website/src/content/docs/scripting/canvas.md
  - website/src/content/docs/scripting/debugging.md
  - website/src/content/docs/scripting/desktop.md
  - website/src/content/docs/scripting/first-script.md
  - website/src/content/docs/scripting/flows.md
  - website/src/content/docs/scripting/handlers-and-modes.md
  - website/src/content/docs/scripting/hands-and-signals.md
  - website/src/content/docs/scripting/limits-and-errors.md
  - website/src/content/docs/scripting/picking-up.md
  - website/src/content/docs/scripting/services.md
  - website/src/content/docs/scripting/sound-and-voice.md
  - website/src/content/docs/scripting/standard-library.md
  - website/src/content/docs/scripting/triggers.md
  - website/src/content/docs/start/examples.md
  - website/src/content/docs/start/first-steps.mdx
  - website/src/content/docs/start/install.mdx
  - website/src/content/docs/start/service.md
  - website/src/content/docs/use/calibrate.md
  - website/src/content/docs/use/gestures.md
  - website/src/content/docs/use/packages.md
  - website/src/content/docs/use/privacy.md
  - website/src/content/docs/use/providers.md
  - website/src/content/docs/use/screens.md
  - website/src/content/docs/use/troubleshooting.md
  - website/src/lib/api.ts
  - website/src/styles/custom.css
  - website/tsconfig.json
ordinal: 25000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Everything a user needs is packed into one README of several hundred lines that also serves contributors, and the scripting API is documented only by `handos api` and the type definitions. Somebody new cannot find how to install, use, script or extend handOs without reading all of it. The site documents the version with milestones M1 to M4, for users rather than contributors.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 The site builds from a clean checkout with one install and one build command, and every internal link resolves
- [x] #2 Pages cover installing, everyday use, settings, every CLI command, scripting, the standard library, packages, permissions and providers
- [x] #3 Every complete Luau example in the pages passes `handos check`, by a command that can be repeated
- [x] #4 Commands, options, defaults and capabilities named in the pages match the source of this version
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. A Starlight site in website/, separate from docs/, which holds measurements and experiments.
2. A checker that runs `handos check` on every complete Luau example in the pages.
3. One subagent per area writes its pages from the source, following website/STYLE.md; the API reference embeds runtime/types/handos.d.luau so that it cannot drift.
4. Pictures of the overlay rendered by `handos trace render` from scenarios/.
5. Review every page against the source, build with a link checker, look at the pages in a browser, add a CI job.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence: AC1 after deleting node_modules, `npm ci` and `npm run build` made 33 pages and the link checker found all internal links valid. AC3 `npm run check-snippets`: 43 examples, 0 failed, with and without luau-lsp 1.71.0; CI repeats it. AC4 a script compared all 33 commands and 66 flags of `handos --help` with the commands page: none missing, none unknown; setting keys and defaults and capability names were compared with settings.rs and caps.rs. Headless screenshots of six pages (desktop and phone; three of them also in the light theme) showed no console errors and no sideways scrolling.

Not tried by anyone: a live webcam, real desktops, a microphone, whisper or an OpenAI-compatible endpoint, `handos apply --watch`. Those pages were written from the source.

Found on the way, not fixed: with luau-lsp on the PATH `handos check` fails a strict script that calls require() on one of its own modules ("Unknown require"), though the script runs; the pages show `:: any` as the way round it. The type definitions mention `config:` for packages, which the settings parser rejects. No `site` is set in astro.config.mjs because nothing says where the site will be hosted, so no sitemap is made.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
A Starlight site in website/ documents the version with milestones M1 to M4 for users: getting started, everyday use, writing scripts, packages and providers, and reference. The API reference is generated from runtime/types/handos.d.luau, and the build fails if a part of it is not shown. `npm run check-snippets` loads every complete example with `handos check`. CI builds the site and checks the examples. README and CONTRIBUTING point to it, and README now names the right colour for the awake badge. The build, the links and all 43 examples pass; nothing was tried with a camera or on a real desktop. Follow-ups: choose where to host it and set `site`; fix require() under luau-lsp.
<!-- SECTION:FINAL_SUMMARY:END -->

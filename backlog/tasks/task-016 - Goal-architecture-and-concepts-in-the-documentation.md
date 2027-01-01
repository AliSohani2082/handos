---
id: TASK-016
title: Goal, architecture and concepts in the documentation
status: Done
assignee:
  - '@claude'
created_date: '2026-12-31T17:58:10Z'
updated_date: '2026-12-31T19:26:29Z'
labels:
  - docs
dependencies:
  - TASK-014
modified_files:
  - website/STYLE.md
  - website/astro.config.mjs
  - website/src/components/Diagram.astro
  - website/src/content/docs/concepts
  - website/src/content/docs/index.mdx
  - website/src/content/docs/intro
  - website/src/diagrams
  - website/src/styles/custom.css
  - website/films/countdown.json
  - website/public/films
  - website/src/films
ordinal: 27000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The documentation says how to do things but not what handOs is for, how it is built, why its scripts are Luau, or how its ideas fit together. The user asked for the goal, the architecture and the choice of the scripting language on the first pages, with diagrams, and for a Concepts section.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 The first pages explain the goal of the project, its architecture and why scripts are written in Luau, and every reason given is one the project itself recorded or the source shows
- [x] #2 Diagrams show the architecture and the concepts, are readable in the light and the dark theme and on a phone, and have a text alternative
- [x] #3 A Concepts section explains each idea a script author meets, and links to the guide that uses it
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. About handOs: goal, architecture, why Luau, from decision-001, the M0 spike and the source.
2. A Diagram component that draws inline SVG in the colours of the theme, 400 units wide so that it can be read on a phone.
3. Concepts: one page per idea with a diagram where it helps, each linking to its guides.
4. Look at all pages in both themes and on a phone.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Sources: decision-001, docs/m0-spike-results.md (spike 4), the module documentation of the crates and the existing guides. No comparison of Luau with other languages is recorded, so the page does not claim one. 12 diagrams looked at in headless Chromium, dark and light at 1280 px and light at 390 px; a script measured that every text fits its box. 44 pages build, all internal links are valid, all snippets pass with luau-lsp.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
The documentation opens with what handOs is for, how it works and why scripts are written in Luau, and a Concepts section explains hands, gestures, signals, modes, the canvas, flows, generations and packages. Twelve inline diagrams follow the theme and carry a text alternative.
<!-- SECTION:FINAL_SUMMARY:END -->

---
id: TASK-018
title: Search, page tools and sidebar icons in the documentation
status: Done
assignee:
  - '@claude'
created_date: '2026-12-31T21:39:11Z'
updated_date: '2026-12-31T22:26:25Z'
labels:
  - docs
dependencies:
  - TASK-016
ordinal: 28000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The user asked for search with a free, open-source tool instead of a hosted service, animated icons beside the pages in the sidebar, a button that copies a page or continues about it in a chat with a language model, and whatever else readers expect of a documentation site. Search existed (Pagefind, part of Starlight) but was easy to miss and could not be narrowed or used from the keyboard. The site has no public address yet, so a chat service cannot open its pages.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Search runs without a hosted service, opens with / or Ctrl+K, can be used with the arrow keys and narrowed to a section, and does not find the lines below the films
- [x] #2 Every page in the sidebar has its own icon that moves when it is pointed at or opened, and stays still for people who prefer reduced motion
- [x] #3 Every page can be copied and opened as Markdown that contains its scripts, tabs, type definitions and the text of its diagrams, and the build fails for a component that has no Markdown form
- [x] #4 A chat about the page opens from its top; on an address that is not public the page is copied so that it can be pasted
- [x] #5 Pages show their section, when they were last changed, and links to edit them and to report a problem; llms.txt, a glossary, a helpful 404 page and a way back to the top exist
- [x] #6 All of it works on a phone, by keyboard and in both themes
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Keep Pagefind; add /, arrow keys and sections as filters around Starlight's dialog.
2. Make Markdown from the source of each page, for the button on top, the .md addresses and llms.txt.
3. Write out the sidebar with a Lucide icon and a CSS motion per page.
4. Footer links, section, version, glossary, 404 page, back to the top.
5. Try it in headless Chromium at four sizes, on a private and on a public host name, then deploy.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Pagefind and Lucide are open source (MIT, ISC) and nothing is loaded from other servers. Tried in headless Chromium: copy with and without the clipboard API, chat links on 127.0.0.1 and on a public host name (the chat sites themselves were replaced by a stub), menu, Escape, search by keyboard, filters, icons with and without reduced motion; 44 pages at 1280 and 390 px without console errors or overflow. The build was seen to fail for an unknown component and for an icon without a page. Left out because they need a server: "was this page helpful" votes and an assistant inside the site.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Search opens with / or Ctrl+K, is used with the arrow keys and filtered by section. Every page has an animated icon in the sidebar and a button that copies it as Markdown, shows the Markdown or opens a chat about it. Added llms.txt, a glossary, edit and report links, dates, the version, a 404 page and a way back to the top. Edit links lead to main and work once the site is merged. Not tried in Firefox or Safari, nor against the real chat services.
<!-- SECTION:FINAL_SUMMARY:END -->

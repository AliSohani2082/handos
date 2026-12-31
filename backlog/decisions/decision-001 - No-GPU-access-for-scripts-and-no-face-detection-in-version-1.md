---
id: decision-001
title: No GPU access for scripts and no face detection in version 1
date: '2026-12-31T12:21:53Z'
status: accepted
---
## Context

<!-- SECTION:CONTEXT:BEGIN -->
handOs is meant to be for hand input what Neovim is for text: the core gives scripts drawing, sound and hand tracking, and everything else is written in Luau. Two further ideas came up: letting a script run its own shaders on the overlay, and recognising the face in front of the camera, so that only the owner's hands can use the computer.
<!-- SECTION:CONTEXT:END -->

## Decision

<!-- SECTION:DECISION:BEGIN -->
The owner decided on 2026-12-31 to keep both out of version 1. Scripts draw with what the canvas offers. Whoever stands in front of the camera can use handOs.
<!-- SECTION:DECISION:END -->

## Consequences

<!-- SECTION:CONSEQUENCES:BEGIN -->
- Shapes, text, pictures, strings, sparks and glow have to be enough for version 1; what is missing is added to the canvas and not to a shader interface.
- Until there is face recognition, handOs is not an access control. A screen that must be protected needs its lock screen.
- Both can be added later without changing scripts that exist.
<!-- SECTION:CONSEQUENCES:END -->


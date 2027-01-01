# Writing pages for the handOs site

The site is for people who **use** handOs: they install it, control their desktop with it, and write
scripts. They are at home in a Linux terminal. They do not know this repository, and most have never
written Luau. Contributors have `README.md` and `CONTRIBUTING.md`.

## Truth

- The source is the truth: code first, then `runtime/types/handos.d.luau`, then `README.md`.
  Look up every option, default, limit, key, path and message before you write it.
- Describe what this version does. No plans, no milestones, no history, no task numbers.
- If something does not work, or only on some desktops, say so where the reader would try it.
- Do not claim speed, accuracy or quality without a number from the source.

## Words

- Write "you". Present tense, active voice, short sentences, plain words. No marketing.
- Lead with what the reader wants to do, then how, then details and limits.
- The project is "handOs"; the command is `handos`. Keep these names the same everywhere: hand,
  gesture, trigger, binding, handler, flow, process, item, canvas, mode, package, capability,
  provider, tracker, daemon.
- British spelling, as in the source: colour, recognise.
- Explain a term where it first appears on the page. "hu" is a hand unit, about a palm's width.
- No emoji. No em-dash chains. Headings in sentence case.
- Do not explain the implementation (crates, threads, sockets) unless the reader needs it to act.
  "About handOs" is the exception: it says how handOs is built and why. Give only reasons that the
  project recorded or the source shows.
- A page under "Concepts" explains one idea and why it exists, without lists of options. It ends with
  `## Used in`, which links to the guides that have them.

## Shape

- Frontmatter has `title` and `description` (one sentence). No `# H1` in the body.
- Open with one or two sentences on what the page helps with. No "In this page we will".
- 60 to 220 lines is usual. One idea per section. Tables for options, prose for ideas.
- Use an aside only for what costs the reader something if missed: `:::caution`, `:::note`, `:::tip`.
- `.md` unless the page uses a component; then `.mdx` with
  `import { Steps, Tabs, TabItem, LinkCard, CardGrid } from '@astrojs/starlight/components';`
- End with links to one to three pages that come next, under `## Next`, when there is an obvious one.
- A new page goes into `src/sidebar.mjs` and gets an icon of its own in `src/icons.ts`: a
  [Lucide](https://lucide.dev) drawing, and a motion that says something about the page. The build
  fails without one.
- A new word for a thing of handOs goes into `reference/glossary.md`.
- Every page is also served as Markdown, for the button on top of it and for llms.txt.
  `src/lib/markdown.ts` replaces the components by what they show; a component that is new there has to
  be added, and the build says so.
- Links are absolute, with a slash at the end: `[Gestures](/use/gestures/)`. Link only to pages in the
  page list. A script function is linked at most once per page, to the API reference.

## Examples

- Shell: ` ```bash `, without a `$`. Say what the reader should see if it is not obvious.
- ` ```luau ` is a **whole script** and has to pass `npm run check-snippets -- <page>`. It starts with
  `local h = handos` (add `local g = handos.gesture` when it helps). A script replaces the reader's
  own, so include `h.std.setup()` whenever the reader needs the pointer or waking by hand.
- ` ```luau fragment ` is a piece that cannot stand alone. Prefer whole scripts.
- ` ```luau title="modules/name.luau" ` is a module for the other scripts on that page.
- ` ```yaml title="handos.yaml" ` is checked too.
- Examples do something a person would want. Handlers are type-checked, so read the definitions.
- Acting on the desktop, sound, network or storage at the top level of a script fails: do it in a
  handler, a flow, a timer or `h.on_ready`.

## Films

Every ` ```luau ` block stands in an example, with a film of the script beside it:

    :::example{film="trigger-tap"}
    ```luau
    …
    ```
    :::

- `films/trigger-tap.json` is the choreography: what the animated hands do, and when. It has the format
  of `../scenarios/`; the head of `scripts/make-films.mjs` lists what a film may have in addition.
- `npm run films` makes the films that are missing or whose script or choreography changed. It performs
  the script from the page with `../target/debug/handos` and needs ffmpeg with libass. Commit what it
  writes to `public/films/` and `src/films/`.
- The site does not build while a script has no film, or a film of other code.
- Say in `expect` what handOs has to do. A film in which it does not happen is not made.
- The lines below a film come from the choreography ("You") and from what handOs reported ("handOs").
  Use `shows` for what can only be seen, such as a note appearing.
- Look at the film before you commit it. Show the gesture once, without hurry, in 3 to 8 seconds.

## Diagrams

`<Diagram name="loop">Caption</Diagram>` in an `.mdx` page draws `src/diagrams/loop.ts`: boxes, arrows and
texts on a grid 400 units wide, so that it can be read on a phone.

- Draw what happens, and not only the parts. One diagram makes one point, and the caption says it.
- `label` says the same in full sentences, for those who cannot see the picture.
- Blue (`script`) is Luau, dashed (`outside`) is not handOs.

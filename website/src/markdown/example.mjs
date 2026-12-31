// The block that shows a script next to a film of it:
//
//   :::example{film="tap"}
//   ```luau
//   …
//   ```
//   :::
//
// `npm run films` makes public/films/tap.mp4 and src/films/tap.json from films/tap.json and the code
// in the block. A Luau block without a film fails the build, and so does a film of other code.
import { existsSync, readFileSync } from 'node:fs';
import { fingerprint } from './snippets.mjs';

const about = (film) => new URL(`../films/${film}.json`, import.meta.url);
const escape = (text) =>
	String(text).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

function figure(name, film) {
	const lines = film.events.map(
		({ t, who, text }) =>
			`<li data-t="${t}" class="film-${who}"><span class="film-who">${who === 'you' ? 'You' : 'handOs'}</span> <span>${escape(text)}</span></li>`,
	);
	const list = `film-${name}`;
	return (
		`<figure class="example-film not-content"><video class="film" src="/films/${name}.mp4" poster="/films/${name}.jpg" ` +
		`controls loop muted playsinline preload="none" aria-label="Film: ${escape(film.title)}" aria-describedby="${list}"></video>` +
		(film.sound ? '<p class="film-sound">This film has sound. Unmute it to listen.</p>' : '') +
		`<ol class="film-events" id="${list}">${lines.join('')}</ol></figure>`
	);
}

const div = (name, children) => ({
	type: 'paragraph',
	data: { hName: 'div', hProperties: { class: name } },
	children,
});

export function examples({ fileURL, sourceFormat }) {
	const where = (node) => `${fileURL?.pathname ?? 'a page'}:${node.position?.start.line ?? '?'}`;
	const html = (value) =>
		sourceFormat === 'mdx'
			? {
					type: 'mdxJsxFlowElement',
					name: 'Fragment',
					attributes: [{ type: 'mdxJsxAttribute', name: 'set:html', value }],
					children: [],
				}
			: { type: 'html', value };
	return {
		name: 'handos-example',
		code(node, ctx) {
			if (node.lang !== 'luau') return;
			const parent = ctx.parent(node);
			if (parent?.type === 'containerDirective' && parent.name === 'example') return;
			// The directive may have been replaced already.
			if (parent?.data?.hProperties?.class === 'example-code') return;
			throw new Error(`${where(node)}: this script needs a film; put it in :::example{film="…"}`);
		},
		containerDirective(node) {
			if (node.name !== 'example') return;
			const name = node.attributes?.film;
			if (!name || !existsSync(about(name))) {
				throw new Error(`${where(node)}: there is no film "${name}"; run \`npm run films -- ${name}\``);
			}
			const film = JSON.parse(readFileSync(about(name), 'utf8'));
			const codes = node.children.filter((c) => c.type === 'code' && c.lang === 'luau').map((c) => c.value);
			if (film.of !== fingerprint(codes)) {
				throw new Error(`${where(node)}: the film "${name}" shows other code; run \`npm run films -- ${name}\``);
			}
			const row = [div('example-code', [...node.children]), html(figure(name, film))];
			// The outer one is what the row measures its room by.
			return div('example', [div('example-row', row)]);
		},
	};
}

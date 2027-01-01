// A page as plain Markdown: for the button on top of it, for `/scripting/flows.md` and for llms-full.txt.
// It is made from the source of the page, with the components replaced by what they show. A component
// that has no replacement here fails the build, so that nothing gets lost silently.
import type { CollectionEntry } from 'astro:content';
import { part } from './api';

type Page = CollectionEntry<'docs'>;

const diagrams = import.meta.glob<{ default: { label: string } }>('../diagrams/*.ts', { eager: true });
const films = import.meta.glob<{ default: { events: { who: string; text: string }[] } }>('../films/*.json', { eager: true });

const quote = (text: string) => text.trim().replace(/^/gm, '> ').replace(/^> $/gm, '>');
const oneLine = (text: string) => text.trim().replace(/\s+/g, ' ');
const attribute = (tag: string, name: string) => tag.match(new RegExp(`\\b${name}="([^"]*)"`))?.[1] ?? '';
/** Without the indentation that all lines share. */
function dedent(text: string) {
	const lines = text.split('\n').filter((line) => line.trim());
	const shared = Math.min(...lines.map((line) => line.match(/^\s*/)![0].length));
	return text.replace(new RegExp(`^\\s{${shared}}`, 'gm'), '');
}

function film(name: string) {
	const { events } = films[`../films/${name}.json`].default;
	const lines = events.map(({ who, text }) => `- ${who === 'you' ? 'You' : 'handOs'}: ${text}`);
	return `\nWhat happens when it runs:\n\n${lines.join('\n')}`;
}

/** The text between two code blocks. */
function prose(text: string): string {
	return text
		.replace(/^import .+ from .+;\n/gm, '')
		.replace(/<Diagram name="(.+?)">([\s\S]*?)<\/Diagram>/g, (_, name, caption) =>
			quote(`Diagram: ${diagrams[`../diagrams/${name}.ts`].default.label} ${oneLine(caption)}`),
		)
		.replace(/<Api part="(.+?)" \/>/g, (_, name) => `\`\`\`luau\n${part(name)}\n\`\`\``)
		.replace(/<video ([^>]*)>[\s\S]*?<\/video>/g, (_, tag) => quote(`Film: ${attribute(tag, 'aria-label')}`))
		.replace(/^[ \t]*<Card ([^>]*)>([\s\S]*?)<\/Card>/gm, (_, tag, body) => `**${attribute(tag, 'title')}.** ${dedent(body).trim()}\n`)
		.replace(
			/^[ \t]*<LinkCard ([^>]*?)\/>/gm,
			(_, tag) => `- [${attribute(tag, 'title')}](${attribute(tag, 'href')}): ${attribute(tag, 'description')}`,
		)
		.replace(/<TabItem label="(.+?)">/g, '**$1**')
		.replace(/^[ \t]*<\/?(CardGrid|Steps|TabItem|Tabs)>$/gm, '')
		.replace(/^:::(note|tip|caution|danger)(?:\[(.+?)\])?\n([\s\S]*?)\n:::$/gm, (_, kind, title, body) =>
			quote(`**${title ?? kind[0].toUpperCase() + kind.slice(1)}:** ${body}`),
		)
		.replace(/\n{3,}/g, '\n\n');
}

export function pageAsMarkdown({ id, body = '', data }: Page): string {
	// Every other piece is a code block, which stays as it is.
	const pieces = body.split(/^([ \t]*```[\s\S]*?^[ \t]*```)$/m);
	let running = '';
	const text = pieces
		.map((piece, i) => {
			if (i % 2) return piece.replace(/^(\s*```luau) fragment/, '$1');
			return prose(
				piece.replace(/^:::(?:example\{film="(.+?)"\})?$/gm, (line, name) => {
					if (name) {
						running = name;
						return '';
					}
					// The end of an example; the end of a note is left to `prose`.
					if (!running) return line;
					const events = film(running);
					running = '';
					return events;
				}),
			);
		})
		.join('');

	const left = text.replace(/```[\s\S]*?```|`[^`\n]*`/g, '').match(/<\/?[A-Z]\w*|^:::.*$/m)?.[0];
	if (left) throw new Error(`${id}: src/lib/markdown.ts does not know how to write "${left}" in Markdown`);
	return `# ${data.title}\n\n${quote(data.description ?? '')}\n\n${text.trim()}\n`;
}

/** `/scripting/flows/` → `/scripting/flows.md`; the home page is `/index.md`. */
export const markdownPath = (id: string) => `/${id || 'index'}.md`;

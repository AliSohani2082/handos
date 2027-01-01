// The list of pages for language models: https://llmstxt.org
import type { APIRoute } from 'astro';
import { markdownPath } from '../lib/markdown';
import { groups } from '../lib/pages';

export const GET: APIRoute = async ({ site }) => {
	const url = (path: string) => (site ? new URL(path, site).href : path);
	const sections = (await groups()).map(
		({ label, pages }) =>
			`## ${label}\n\n${pages.map(({ id, data }) => `- [${data.title}](${url(markdownPath(id))}): ${data.description}`).join('\n')}`,
	);
	return new Response(`# handOs

> Control a Linux desktop with your hands through a webcam, and script in Luau what they do.

Every page is also there as Markdown, at its address with \`.md\` in place of the last slash. All of
them in one file: [llms-full.txt](${url('/llms-full.txt')}).

${sections.join('\n\n')}
`);
};

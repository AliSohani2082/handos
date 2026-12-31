// All pages in one file, in reading order.
import type { APIRoute } from 'astro';
import { pageAsMarkdown } from '../lib/markdown';
import { groups } from '../lib/pages';

export const GET: APIRoute = async () => {
	const pages = (await groups()).flatMap((group) => group.pages);
	return new Response(pages.map((page) => `<!-- /${page.id}/ -->\n\n${pageAsMarkdown(page)}`).join('\n'));
};

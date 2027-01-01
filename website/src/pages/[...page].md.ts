import type { APIRoute, GetStaticPaths } from 'astro';
import { getCollection } from 'astro:content';
import { pageAsMarkdown } from '../lib/markdown';

export const getStaticPaths = (async () =>
	(await getCollection('docs', ({ id }) => id !== '404')).map((page) => ({
		params: { page: page.id || 'index' },
		props: { page },
	}))) satisfies GetStaticPaths;

export const GET: APIRoute = ({ props }) =>
	new Response(pageAsMarkdown(props.page), { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });

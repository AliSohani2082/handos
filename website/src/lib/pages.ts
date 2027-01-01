import { getEntry } from 'astro:content';
import { sidebar } from '../sidebar.mjs';

/** The groups of the sidebar with their pages, in reading order. */
export const groups = () =>
	Promise.all(
		sidebar.map(async ({ label, items }) => ({
			label,
			pages: await Promise.all(
				items.map(async (id) => {
					const page = await getEntry('docs', id);
					if (!page) throw new Error(`src/sidebar.mjs names "${id}", which is not a page`);
					return page;
				}),
			),
		})),
	);

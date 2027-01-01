import { defineRouteMiddleware } from '@astrojs/starlight/route-data';
import { markdownPath } from './lib/markdown';

/** Tells programs that read a page where its Markdown is, and other sites which picture to show. */
export const onRequest = defineRouteMiddleware(({ locals, site }) => {
	const { head, id } = locals.starlightRoute;
	if (id === '404') return;
	head.push({ tag: 'link', attrs: { rel: 'alternate', type: 'text/markdown', href: markdownPath(id) } });
	if (site) {
		head.push({ tag: 'meta', attrs: { property: 'og:image', content: new URL('/air-strings.jpg', site).href } });
	}
});

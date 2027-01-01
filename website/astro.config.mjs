import { satteri } from '@astrojs/markdown-satteri';
import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';
import starlightLinksValidator from 'starlight-links-validator';
import { examples } from './src/markdown/example.mjs';
import { repository, sidebar } from './src/sidebar.mjs';

// The public address, once there is one: `SITE_URL=https://… npm run build`. It adds the sitemap, the
// canonical links and the picture that other sites show with a link.
const site = process.env.SITE_URL;

export default defineConfig({
	site,
	markdown: { processor: satteri({ mdastPlugins: [examples] }) },
	integrations: [
		starlight({
			title: 'handOs',
			description: 'Control a Linux desktop with your hands, and script what they do.',
			social: [{ icon: 'github', label: 'GitHub', href: repository }],
			components: {
				EditLink: './src/components/EditLink.astro',
				MarkdownContent: './src/components/MarkdownContent.astro',
				PageTitle: './src/components/PageTitle.astro',
				Search: './src/components/Search.astro',
				Sidebar: './src/components/Sidebar.astro',
				SiteTitle: './src/components/SiteTitle.astro',
			},
			routeMiddleware: './src/head.ts',
			editLink: { baseUrl: `${repository}/edit/main/website/` },
			lastUpdated: true,
			// Search is Pagefind: an index that the build makes and the browser reads. The lines below a
			// film repeat the script beside it.
			pagefind: { index: { excludeSelectors: ['.film-events', '.film-sound'] } },
			// A script stands beside its film, so its long lines wrap instead of hiding.
			expressiveCode: { defaultProps: { overridesByLang: { luau: { wrap: true } } } },
			customCss: ['./src/styles/custom.css', './src/styles/icons.css'],
			plugins: [starlightLinksValidator()],
			sidebar,
		}),
	],
});

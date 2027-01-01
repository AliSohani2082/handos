import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';
import starlightLinksValidator from 'starlight-links-validator';

const repository = 'https://github.com/AliSohani2082/handos';

export default defineConfig({
	integrations: [
		starlight({
			title: 'handOs',
			description: 'Control a Linux desktop with your hands, and script what they do.',
			social: [{ icon: 'github', label: 'GitHub', href: repository }],
			customCss: ['./src/styles/custom.css'],
			plugins: [starlightLinksValidator()],
			sidebar: [
				{
					label: 'Get started',
					items: ['start/install', 'start/first-steps', 'start/examples', 'start/service'],
				},
				{
					label: 'Everyday use',
					items: [
						'use/gestures',
						'use/calibrate',
						'use/screens',
						'use/packages',
						'use/providers',
						'use/privacy',
						'use/troubleshooting',
					],
				},
				{
					label: 'Write scripts',
					items: [
						'scripting/first-script',
						'scripting/triggers',
						'scripting/handlers-and-modes',
						'scripting/hands-and-signals',
						'scripting/desktop',
						'scripting/canvas',
						'scripting/picking-up',
						'scripting/flows',
						'scripting/sound-and-voice',
						'scripting/services',
						'scripting/standard-library',
						'scripting/debugging',
						'scripting/limits-and-errors',
					],
				},
				{
					label: 'Share and extend',
					items: ['extend/write-a-package', 'extend/write-a-provider'],
				},
				{
					label: 'Reference',
					items: [
						'reference/commands',
						'reference/settings',
						'reference/capabilities',
						'reference/files',
						'reference/api',
					],
				},
			],
		}),
	],
});

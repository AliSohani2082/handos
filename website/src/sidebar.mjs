export const repository = 'https://github.com/AliSohani2082/handos';

// The pages in reading order. The sidebar, the previous and next links, llms.txt and llms-full.txt
// follow it. A new page also needs an icon in src/icons.ts.
export const sidebar = [
	{
		label: 'About handOs',
		items: ['intro/goal', 'intro/architecture', 'intro/why-luau'],
	},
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
		label: 'Concepts',
		items: [
			'concepts/hands',
			'concepts/gestures',
			'concepts/signals',
			'concepts/modes',
			'concepts/canvas',
			'concepts/flows',
			'concepts/generations',
			'concepts/packages',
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
			'reference/glossary',
		],
	},
];

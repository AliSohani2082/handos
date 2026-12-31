export default {
	height: 216,
	label: 'What you see, from back to front: your windows, the items of your scripts, and what belongs to handOs itself, such as the badge, the hold ring and messages. Clicks of a real mouse pass through the two upper layers to your windows.',
	boxes: [
		{ at: [10, 116, 250, 84], title: 'Your windows', kind: 'outside' },
		{ at: [40, 56, 250, 78], title: 'Items of your scripts', lines: ['text, pictures, strings, hands'], kind: 'script' },
		{ at: [70, 8, 250, 62], title: 'handOs itself', lines: ['badge, hold ring, messages'] },
	],
	arrows: [{ path: [[352, 14], [352, 180]], label: 'a real mouse click', at: [390, 206], anchor: 'end' }],
};

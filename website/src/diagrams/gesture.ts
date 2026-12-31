export default {
	height: 356,
	label: 'A trigger such as a pinch held for 0.4 seconds is watched on every frame. A gesture that lasts calls began, then changed while it stays, and then ended, or cancelled if it is interrupted. A gesture that happens in an instant calls fired.',
	boxes: [
		{ at: [70, 8, 260, 52], title: 'Trigger', lines: ['watched on every camera frame'] },
		{ at: [30, 112, 150, 36], lines: ['began'], kind: 'script', mono: true },
		{ at: [30, 192, 150, 36], lines: ['changed'], kind: 'script', mono: true },
		{ at: [30, 288, 110, 36], lines: ['ended'], kind: 'script', mono: true },
		{ at: [160, 288, 110, 36], lines: ['cancelled'], kind: 'script', mono: true },
		{ at: [270, 112, 110, 36], lines: ['fired'], kind: 'script', mono: true },
	],
	arrows: [
		{ path: [[105, 62], [105, 110]], label: 'it lasts', at: [115, 90] },
		{ path: [[318, 62], [318, 110]], label: 'an instant', at: [308, 90], anchor: 'end' },
		{ path: [[105, 150], [105, 190]] },
		{ path: [[182, 202], [212, 202], [212, 218], [184, 218]], label: 'each frame', at: [220, 214] },
		{ path: [[80, 230], [80, 286]], label: 'let go', at: [72, 264], anchor: 'end' },
		{ path: [[150, 230], [215, 286]], label: 'interrupted', at: [200, 262] },
	],
	texts: [
		{ at: [325, 168], text: 'tap, swipe,', anchor: 'middle' },
		{ at: [325, 185], text: 'shake, crossing', anchor: 'middle' },
	],
};

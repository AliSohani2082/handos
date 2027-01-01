export default {
	height: 300,
	label: 'A process owns what it makes: items, child tasks, claims on hands, pushed modes and held keys. When it returns, fails, times out or is cancelled, all of that is released.',
	boxes: [
		{ at: [100, 8, 200, 34], lines: ['a trigger starts the flow'] },
		{ at: [10, 78, 380, 136], title: 'Process', kind: 'group' },
		{ at: [22, 112, 112, 40], lines: ['items it drew'], kind: 'script' },
		{ at: [144, 112, 112, 40], lines: ['child tasks'], kind: 'script' },
		{ at: [266, 112, 112, 40], lines: ['pushed modes'], kind: 'script' },
		{ at: [22, 162, 112, 40], lines: ['claims on hands'], kind: 'script' },
		{ at: [144, 162, 112, 40], lines: ['held keys'], kind: 'script' },
		{ at: [266, 162, 112, 40], lines: ['recordings'], kind: 'script' },
		{ at: [60, 254, 280, 38], lines: ['all of it is released'] },
	],
	arrows: [
		{ path: [[200, 44], [200, 76]] },
		{ path: [[200, 216], [200, 252]], label: 'returns, fails or is cancelled', at: [210, 239] },
	],
};

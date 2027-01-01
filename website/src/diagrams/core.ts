export default {
	height: 330,
	label: 'Your script, packages and the standard library are written in Luau. They use the handos API of the core, which does hand tracking, gestures, the canvas, sound, and the desktop. The core stands between them and Linux.',
	boxes: [
		{ at: [10, 10, 380, 106], title: 'What your hands do: Luau', kind: 'group' },
		{ at: [22, 46, 106, 56], title: 'Your script', kind: 'script' },
		{ at: [138, 46, 106, 56], title: 'Packages', lines: ['from others'], kind: 'script' },
		{ at: [254, 46, 124, 56], title: 'Standard library', lines: ['the pointer'], kind: 'script' },
		{ at: [10, 162, 380, 100], title: 'What makes it possible: the core', kind: 'group' },
		{ at: [22, 196, 82, 52], lines: ['hand', 'tracking'] },
		{ at: [113, 196, 82, 52], lines: ['gestures'] },
		{ at: [204, 196, 82, 52], lines: ['drawing,', 'sound'] },
		{ at: [295, 196, 83, 52], lines: ['pointer,', 'keyboard'] },
		{ at: [10, 288, 380, 34], lines: ['your Linux desktop, webcam and speakers'], kind: 'outside' },
	],
	arrows: [
		{ path: [[200, 118], [200, 160]], label: 'the handos API', at: [212, 144], both: true },
		{ path: [[200, 264], [200, 286]], both: true },
	],
};

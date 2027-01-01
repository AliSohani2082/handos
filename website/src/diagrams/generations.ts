export default {
	height: 336,
	label: 'handos apply loads the new scripts beside the running ones. If they load, they take over in one step and the old generation is cleaned up. If they do not load, the running generation stays and you see the error.',
	boxes: [
		{ at: [10, 8, 170, 52], title: 'Generation 1', lines: ['runs'], kind: 'script' },
		{ at: [220, 8, 170, 52], title: 'handos apply', lines: ['with changed files'] },
		{ at: [220, 100, 170, 52], title: 'Generation 2', lines: ['is loaded beside it'], kind: 'script' },
		{ at: [220, 220, 170, 104], title: 'It loads', lines: ['2 takes over in one step,', 'and 1 lets go of', 'keys, items, sound'], kind: 'script' },
		{ at: [10, 220, 170, 104], title: 'It does not load', lines: ['1 runs on as if nothing', 'had happened, and you', 'see the error'], kind: 'script' },
	],
	arrows: [
		{ path: [[305, 62], [305, 98]] },
		{ path: [[305, 154], [305, 218]] },
		{ path: [[240, 154], [240, 186], [95, 186], [95, 218]] },
		{ path: [[60, 62], [60, 218]], dashed: true, label: 'meanwhile', at: [70, 140] },
	],
};

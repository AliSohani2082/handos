export default {
	height: 330,
	label: 'When a script wants to act, handOs asks two questions. Do the permissions in handos.yaml allow it? This holds for every script. Was it granted? This is asked of packages only. If either answer is no, the call fails with the error capability_denied.',
	boxes: [
		{ at: [10, 8, 112, 44], title: 'Your script', kind: 'script' },
		{ at: [148, 8, 112, 44], title: 'A package', kind: 'script' },
		{ at: [10, 96, 250, 56], title: 'Allowed in handos.yaml?', lines: ['permissions: for everyone'] },
		{ at: [148, 196, 112, 56], title: 'Granted?', lines: ['handos grant'] },
		{ at: [10, 288, 250, 34], lines: ['it happens'] },
		{ at: [300, 146, 90, 64], title: 'Error', lines: ['capability_', 'denied'], kind: 'outside' },
	],
	arrows: [
		{ path: [[66, 54], [66, 94]] },
		{ path: [[204, 54], [204, 94]] },
		{ path: [[66, 154], [66, 286]], label: 'yes', at: [76, 224] },
		{ path: [[204, 154], [204, 194]], label: 'yes', at: [214, 179] },
		{ path: [[204, 254], [204, 286]], label: 'yes', at: [214, 275] },
		{ path: [[262, 124], [345, 124], [345, 144]], label: 'no', at: [300, 116] },
		{ path: [[262, 224], [345, 224], [345, 212]], label: 'no', at: [300, 240] },
	],
};

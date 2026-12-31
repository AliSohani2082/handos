// The 21 points of a right hand, seen from the back.
const wrist = [150, 300], palm = [150, 222];
const fingers: Record<string, [number, number][]> = {
	thumb: [[112, 276], [82, 240], [62, 208], [44, 180]],
	index: [[112, 186], [104, 134], [99, 100], [95, 68]],
	middle: [[142, 178], [140, 118], [139, 80], [138, 46]],
	ring: [[170, 184], [176, 128], [179, 94], [182, 62]],
	pinky: [[196, 200], [208, 158], [215, 132], [222, 106]],
};
export default {
	height: 340,
	label: 'The points of a hand: the wrist, the palm centre, and four points on each finger. On the index finger they are called tip, dip, pip and mcp, from the end to the knuckle. The width of the palm is about one hand unit.',
	lines: [
		[wrist, ...fingers.thumb],
		[wrist, ...fingers.index],
		fingers.middle,
		fingers.ring,
		[wrist, ...fingers.pinky],
		[fingers.index[0], fingers.middle[0], fingers.ring[0], fingers.pinky[0]],
	] as [number, number][][],
	dots: [wrist, ...Object.values(fingers).flat(), palm] as [number, number][],
	texts: [
		{ at: [84, 65], text: 'tip', anchor: 'end', kind: 'mono' },
		{ at: [88, 100], text: 'dip', anchor: 'end', kind: 'mono' },
		{ at: [93, 134], text: 'pip', anchor: 'end', kind: 'mono' },
		{ at: [101, 184], text: 'mcp', anchor: 'end', kind: 'mono' },
		{ at: [162, 306], text: 'wrist', kind: 'mono' },
		{ at: [265, 214], text: 'palm.center', kind: 'mono' },
		{ at: [30, 172], text: 'thumb', anchor: 'middle' },
		{ at: [95, 52], text: 'index', anchor: 'middle' },
		{ at: [138, 30], text: 'middle', anchor: 'middle' },
		{ at: [184, 46], text: 'ring', anchor: 'middle' },
		{ at: [232, 92], text: 'pinky', anchor: 'middle' },
		{ at: [265, 246], text: 'about 1 hu:' },
		{ at: [265, 263], text: 'a palm’s width' },
	],
	arrows: [{ path: [[106, 250], [194, 250]], both: true }, { path: [[258, 250], [204, 250]], dashed: true },
		{ path: [[258, 210], [160, 221]], dashed: true }],
};

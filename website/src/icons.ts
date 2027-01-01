// The icon of every page and how it moves when the page is pointed at or opened. The drawings are
// Lucide's (ISC licence); the motions are in src/styles/icons.css.
import {
	Activity,
	Blocks,
	BookA,
	Braces,
	Brush,
	Bug,
	Cable,
	Compass,
	Crosshair,
	Download,
	FlaskConical,
	FolderTree,
	Footprints,
	Gauge,
	Globe,
	Hand,
	HandGrab,
	KeyRound,
	Keyboard,
	Layers,
	Library,
	Monitor,
	Moon,
	MousePointerClick,
	Package,
	PackagePlus,
	PencilLine,
	Plug,
	Power,
	RotateCcwClock,
	Route,
	Ruler,
	Settings,
	Shapes,
	ShieldCheck,
	SquareFunction,
	Terminal,
	Timer,
	ToggleRight,
	Volume2,
	Workflow,
	Wrench,
	Zap,
	type IconNode,
} from 'lucide';
import { sidebar } from './sidebar.mjs';

type Motion =
	| 'back'
	| 'beat'
	| 'draw'
	| 'drop'
	| 'flash'
	| 'left'
	| 'lift'
	| 'pop'
	| 'right'
	| 'swing'
	| 'turn'
	| 'wave';

interface PageIcon {
	icon: IconNode;
	/** One motion for the whole icon, or motions of its parts, one after the other. The numbers are the
	 *  places of the parts in the drawing; those in one list move together. */
	motion: Motion | [parts: number[], motion: Motion][];
	/** The point it turns around or grows from, on the 24 × 24 grid. The middle, unless given. */
	around?: [number, number];
}

const icons: Record<string, PageIcon> = {
	'intro/goal': { icon: Compass, motion: [[[1], 'swing']] },
	'intro/architecture': { icon: Layers, motion: [[[0], 'lift'], [[1], 'lift'], [[2], 'lift']] },
	'intro/why-luau': { icon: Moon, motion: 'swing' },

	'start/install': { icon: Download, motion: [[[0, 2], 'drop']] },
	'start/first-steps': { icon: Footprints, motion: [[[0, 3], 'flash'], [[1, 2], 'flash']] },
	'start/examples': { icon: FlaskConical, motion: 'swing', around: [12, 2] },
	'start/service': { icon: Power, motion: [[[0], 'drop'], [[1], 'draw']] },

	'use/gestures': { icon: Hand, motion: 'wave', around: [12, 22] },
	'use/calibrate': { icon: Crosshair, motion: 'beat' },
	'use/screens': { icon: Monitor, motion: [[[0], 'draw'], [[1, 2], 'pop']], around: [12, 21] },
	'use/packages': { icon: Package, motion: 'lift' },
	'use/providers': { icon: Plug, motion: [[[1, 3], 'drop']] },
	'use/privacy': { icon: ShieldCheck, motion: [[[1], 'draw']] },
	'use/troubleshooting': { icon: Wrench, motion: 'swing', around: [17, 7] },

	'concepts/hands': { icon: Ruler, motion: [[[3], 'draw'], [[2], 'draw'], [[1], 'draw'], [[4], 'draw']] },
	'concepts/gestures': { icon: Zap, motion: 'flash' },
	'concepts/signals': { icon: Activity, motion: 'draw' },
	'concepts/modes': { icon: ToggleRight, motion: [[[0], 'right']] },
	'concepts/canvas': { icon: Shapes, motion: [[[0], 'lift'], [[1], 'lift'], [[2], 'lift']] },
	'concepts/flows': { icon: Route, motion: [[[0], 'draw']] },
	'concepts/generations': { icon: RotateCcwClock, motion: 'back' },
	'concepts/packages': { icon: Blocks, motion: [[[1], 'drop']] },

	'scripting/first-script': { icon: PencilLine, motion: [[[0], 'draw'], [[1, 2], 'right']] },
	'scripting/triggers': {
		icon: MousePointerClick,
		motion: [[[2], 'draw'], [[1], 'draw'], [[3], 'draw'], [[0], 'draw'], [[4], 'beat']],
		around: [9, 9],
	},
	'scripting/handlers-and-modes': { icon: SquareFunction, motion: [[[1], 'draw'], [[2], 'draw']] },
	'scripting/hands-and-signals': { icon: Gauge, motion: [[[0], 'swing']], around: [12, 14] },
	'scripting/desktop': {
		icon: Keyboard,
		motion: [[[5], 'flash'], [[7], 'flash'], [[0], 'flash'], [[1], 'flash'], [[2], 'flash'], [[3], 'flash'], [[4], 'flash'], [[6], 'flash']],
	},
	'scripting/canvas': { icon: Brush, motion: 'swing', around: [21, 3] },
	'scripting/picking-up': { icon: HandGrab, motion: 'beat', around: [12, 18] },
	'scripting/flows': { icon: Workflow, motion: [[[0], 'flash'], [[1], 'draw'], [[2], 'flash']] },
	'scripting/sound-and-voice': { icon: Volume2, motion: [[[1], 'flash'], [[2], 'flash']] },
	'scripting/services': { icon: Globe, motion: [[[1], 'draw'], [[2], 'draw']] },
	'scripting/standard-library': { icon: Library, motion: [[[3], 'lift'], [[2], 'lift'], [[1], 'lift'], [[0], 'lift']] },
	'scripting/debugging': { icon: Bug, motion: 'wave' },
	'scripting/limits-and-errors': { icon: Timer, motion: [[[1], 'turn']], around: [12, 14] },

	'extend/write-a-package': { icon: PackagePlus, motion: [[[1, 2], 'pop']], around: [19, 17] },
	'extend/write-a-provider': { icon: Cable, motion: [[[2], 'draw']] },

	'reference/commands': { icon: Terminal, motion: [[[0], 'flash'], [[1], 'right']] },
	'reference/settings': { icon: Settings, motion: 'turn' },
	'reference/capabilities': { icon: KeyRound, motion: 'swing', around: [15.5, 8.5] },
	'reference/files': { icon: FolderTree, motion: [[[0], 'lift'], [[1], 'lift']] },
	'reference/api': { icon: Braces, motion: [[[0], 'left'], [[1], 'right']] },
	'reference/glossary': { icon: BookA, motion: [[[1], 'draw'], [[2], 'draw']] },
};

export function pageIcon(page: string): PageIcon {
	const icon = icons[page];
	if (!icon) throw new Error(`src/icons.ts has no icon for "${page}"`);
	return icon;
}

const pages = sidebar.flatMap((group) => group.items);
const unused = Object.keys(icons).filter((page) => !pages.includes(page));
if (unused.length) throw new Error(`src/icons.ts has icons for pages that do not exist: ${unused.join(', ')}`);

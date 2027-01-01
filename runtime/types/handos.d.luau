-- The handOs scripting API: type definitions for luau-lsp, and the text `handos api` prints.
--
-- Positions are screen pixels, x to the right and y downwards. Times are seconds. "hu" is a hand
-- unit, about the width of a palm, so that a gesture means the same near the camera and far away.
-- Angles are radians.

-- Everything the API has. Scripts write `local h = handos`.
--
-- A function raises an error table `{ code, message, where }`; `pcall` catches it. The codes are
-- "capability_denied", "timeout", "provider_error", "http_error", "invalid_argument", "load_phase",
-- "asleep" and "unsupported". A misspelt option is an "invalid_argument" error.
--
-- The top level of a script only declares things. Acting on the desktop, sound, network and
-- storage there raises "load_phase": do it in a handler, a flow, a timer or `h.on_ready`.
--
-- Functions marked "Waits" pause the handler or flow that calls them until they are done. They
-- cannot be called at the top level, in a cleanup, in a coroutine of your own, or in a function
-- that must answer at once (`h.gesture.custom`, `accepts`).
--
-- The user's own scripts may do everything `permissions:` in handos.yaml does not forbid. A
-- package may do only what was granted to it; "Needs" names the capability.
declare handos: {
	-- Calls `handler` when `trigger` happens. A function is called once, when the gesture begins,
	-- or when a gesture that happens in an instant fires. A table of functions is called per phase.
	-- A handler that fails three times in ten seconds is switched off.
	--
	-- local pinch = h.gesture.pinch({ hand = h.hand.right })
	-- h.on(pinch:tap(), function(e) h.desktop.click("left") end)
	on: (trigger: Trigger, handler: Handlers | ((e: Event) -> ...any), opts: OnOptions?) -> Handle,

	-- Gestures, as values that say what to watch for. Nothing happens until one is given to
	-- `h.on`, `h.flow`, `p:wait` or `h.interact.grab`.
	--
	-- local g = h.gesture
	-- local palm = g.all({ g.pose({ is = "open" }), g.facing({ side = "palm" }) })
	-- h.on(palm:hold(0.5), function() h.notify("hello") end)
	gesture: {
		-- The thumb tip meets another fingertip. Without options: the index finger of either hand.
		-- A finger folded into the palm does not pinch, and a pinch that turns into a fist is
		-- cancelled.
		pinch: (opts: PinchOptions?) -> Trigger,
		-- Two points are close to each other. Between two hands the distance is taken in the
		-- camera picture, and the hands must be about equally far from the camera.
		near: (opts: NearOptions) -> Trigger,
		-- The hand makes one of the named shapes.
		pose: (opts: PoseOptions) -> Trigger,
		-- The palm, or the back of the hand, faces the camera.
		facing: (opts: FacingOptions?) -> Trigger,
		-- The listed fingers are straight.
		extended: (opts: ExtendedOptions) -> Trigger,
		-- A shake or a swipe. It happens in an instant, so it cannot be held or tapped.
		motion: (opts: MotionOptions) -> Trigger,
		-- A fingertip crosses a line: what plucks a string. It happens in an instant, and the event
		-- says which `finger`, where `along` the line, how fast and from which `side`.
		--
		-- local left, right = h.hand.left.index.tip, h.hand.right.index.tip
		-- local cord = h.canvas.string({ from = left, to = right })
		-- h.on(h.gesture.cross({ line = cord }), function(e) cord:pluck(e.along) end)
		cross: (opts: CrossOptions) -> Trigger,
		-- A point is inside a region.
		inside: (opts: InsideOptions) -> Trigger,
		-- The hand is in view of the camera.
		present: (opts: PresentOptions?) -> Trigger,
		-- Your own gesture. `fn` is called once for every camera frame and returns a score from 0
		-- to 1, or true or false. It cannot wait. It is switched off if it fails, or takes more than
		-- a few milliseconds of every frame.
		custom: (name: string, fn: () -> (number | boolean), opts: ThresholdOptions?) -> Trigger,
		-- Not part of this version: raises "unsupported".
		learned: (opts: { hand: HandSel?, is: string }) -> Trigger,
		-- All of them at once. Every `h.hand.any` in one trigger means the same hand.
		all: (triggers: { Trigger }) -> Trigger,
		-- At least one of them.
		any: (triggers: { Trigger }) -> Trigger,
		-- None of them. Here `h.hand.any` means any hand at all.
		none: (triggers: { Trigger }) -> Trigger,
		-- The second of exactly two, if it began within `within` seconds (default 0.8) after the
		-- first began.
		seq: (triggers: { Trigger }, within: number?) -> Trigger,
	},

	-- The two hands, and their parts as points and numbers that move with them.
	--
	-- local tip = h.hand.right.index.tip
	-- h.canvas.shape({ kind = "ellipse", at = tip, size = 24 })
	-- local at = tip:get()
	-- if at then print(at.x, at.y) end
	hand: {
		-- The user's left hand.
		left: Hand,
		-- The user's right hand.
		right: Hand,
		-- Stands for either hand in a gesture. It has no parts of its own.
		any: AnyHand,
		-- The opposite hand. Takes `h.hand.left` or `h.hand.right`.
		other: (hand: Hand) -> Hand,
	},

	-- `h.point(x, y)` or `h.point({ x, y })` is a fixed point on the screen.
	--
	-- local corner = h.point.output(0.9, 0.1)
	point: (((x: number, y: number) -> Point)
		& ((at: { number } | { x: number, y: number }) -> Point)
		& PointOutput),

	-- Points and numbers made from other points and numbers. The host computes them on every
	-- frame, so nothing runs in the script while they change.
	--
	-- local L, R = h.hand.left, h.hand.right
	-- local middle = h.signal.mid(L.index.tip, R.index.tip)
	-- h.canvas.text({ text = "here", at = middle })
	signal: {
		-- The point between `a` and `b`: `a` at `t` = 0, `b` at `t` = 1.
		lerp: (a: PointLike, b: PointLike, t: NumberLike) -> Point,
		-- Halfway between two points.
		mid: (a: PointLike, b: PointLike) -> Point,
		-- How far apart two points are, in pixels.
		distance: (a: PointLike, b: PointLike) -> Number,
		-- The direction from `a` to `b` in radians: 0 points right, and it grows clockwise.
		angle: (a: PointLike, b: PointLike) -> Number,
		-- A number that never changes.
		constant: (value: number) -> Number,
		-- Chases `target` like a weight on a spring.
		spring: (target: NumberLike, opts: SpringOptions?) -> Number,
		-- Goes from 0 to 1 once, over `seconds`, starting now.
		timer: (seconds: number) -> Number,
	},

	-- The pointer, the keyboard, the clipboard, windows and pictures of the screen.
	--
	-- While handOs sleeps, is paused or is being calibrated, nothing moves, clicks or types: what
	-- waits for an answer raises "asleep", and the rest does nothing. Whatever a script holds down
	-- is released then, and also when the handler that pressed it fails or its flow ends.
	--
	-- h.desktop.pointer.follow(h.hand.right.aim)
	-- h.on(h.gesture.motion({ kind = "swipe", direction = "left" }), function()
	-- h.desktop.key("alt+tab")
	-- end)
	desktop: {
		-- The mouse pointer.
		pointer: {
			-- Where the pointer is.
			position: Point,
			-- Moves the pointer with a point on every frame, until the handle is removed.
			-- Needs input.pointer.
			follow: (point: PointLike, opts: FollowOptions?) -> Handle,
			-- Moves the pointer there once. Raises if the point is nowhere now.
			-- Needs input.pointer.
			move: (point: PointLike) -> (),
			-- Moves the pointer by so many pixels. Needs input.pointer.
			move_by: (dx: number, dy: number) -> (),
			-- Presses a button and keeps it down. The default is "left". Needs input.pointer.
			down: (button: MouseButton?) -> (),
			-- Releases a button. The default is "left". Needs input.pointer.
			up: (button: MouseButton?) -> (),
		},
		-- Clicks, by default with the left button where the pointer is. Needs input.pointer.
		click: (button: MouseButton?, opts: ClickOptions?) -> (),
		-- Scrolls: moves what is under the pointer by so many pixels, as a finger on a touch screen
		-- does. `scroll(0, 0)` ends a scroll, so that the page can glide on. Needs input.pointer.
		scroll: (dx: number, dy: number) -> (),
		-- Presses keys together, such as "ctrl+shift+t". Needs input.keyboard.
		key: (chord: string) -> (),
		-- Holds a key down. Needs input.keyboard.
		key_down: (key: string) -> (),
		-- Releases a key. Needs input.keyboard.
		key_up: (key: string) -> (),
		-- Waits. Types text where the keyboard focus is, at most 100 000 bytes.
		-- Needs input.keyboard.
		type: (text: string) -> (),
		-- Waits. Puts text into a window: with `at`, clicks there first. Needs input.keyboard; with
		-- `at` also input.pointer; to paste also clipboard.read and clipboard.write.
		insert_text: (text: string, opts: InsertTextOptions?) -> (),
		-- Waits. Pastes a picture: with `at`, clicks there first. Once a program has taken it, the
		-- clipboard gets back what was on it before. Needs input.keyboard, input.pointer,
		-- clipboard.read and clipboard.write.
		insert_image: (image: Image, opts: InsertImageOptions?) -> (),
		-- The clipboard.
		clipboard: {
			-- Waits. What is on the clipboard, or nil if it is empty. Needs clipboard.read.
			get: () -> (string | Image)?,
			-- Waits. Puts a string or a picture on the clipboard. Needs clipboard.write.
			set: (value: string | Image) -> (),
		},
		-- Waits. The window at a point, or nil. Needs windows.read.
		window_at: (point: PointLike) -> Window?,
		-- Waits. The window that has the focus, or nil. Needs windows.read.
		active_window: () -> Window?,
		-- Waits. Every window. Needs windows.read.
		windows: () -> { Window },
		-- Waits. Brings a window, or a window's `id`, to the front. Needs windows.focus.
		focus: (window: Window | string) -> (),
		-- Waits. A picture of the screen, a region or one output. Needs screen.capture.
		screenshot: (opts: ScreenshotOptions?) -> Image,
		-- Waits. Runs a program without a shell and collects what it prints.
		-- Needs process.spawn:<cmd>.
		exec: (cmd: string, args: { string }?, opts: ExecOptions?) -> ExecResult,
		-- The screens and where they are.
		outputs: () -> { Output },
	},

	-- What is drawn over the screen. Each function makes an item and returns it. An item needs
	-- `at`, or only an `offset` if it goes into a group; lines, strokes and strings place
	-- themselves. Items made in a flow are removed when it ends; scripts may have 2000 at a time.
	--
	-- local label = h.canvas.text({ text = "hi", at = h.hand.right.palm.center })
	-- label:animate({ opacity = 0 }, 1)
	canvas: {
		-- Text, with an optional box behind it.
		text: (opts: TextOptions) -> Item,
		-- A picture from a file or a screenshot. A file outside the package needs fs.read:<path>.
		image: (opts: ImageOptions) -> Item,
		-- A rectangle, ellipse, line or polyline.
		--
		-- local left, right = h.hand.left.index.tip, h.hand.right.index.tip
		-- h.canvas.shape({ kind = "line", points = { left, right }, stroke = "cyan", glow = 8 })
		shape: (opts: ShapeOptions) -> Item,
		-- A path drawn by a moving point, until `:finish()`.
		--
		-- local pen = h.canvas.stroke({ from = h.hand.right:pinch("index").point, color = "cyan" })
		stroke: (opts: StrokeOptions) -> Item,
		-- A taut line between two points that vibrates when plucked with `:pluck()`.
		--
		-- local L, R = h.hand.left, h.hand.right
		-- local s = h.canvas.string({ from = L:pinch("index").point, to = R:pinch("index").point })
		string: (opts: StringOptions) -> Item,
		-- Several items that move, fade and are removed as one.
		group: (opts: GroupOptions) -> Item,
		-- The skeleton handOs draws for a hand, to restyle or hide. It cannot be removed.
		skeleton: (hand: HandName) -> Item,
		-- This package's items with a tag, oldest first.
		find: (opts: FindOptions) -> { Item },
		-- Calls `fn` for every item with a tag: those there are, and those still to come.
		each: (opts: FindOptions, fn: (item: Item) -> ...any) -> Handle,
		-- Throws sparks from a point. Nothing happens if the point is nowhere now.
		--
		-- h.canvas.burst({ at = h.hand.right.index.tip, color = "yellow" })
		burst: (opts: BurstOptions) -> (),
		-- Turns handOs's own feedback off or back on.
		feedback: (opts: FeedbackOptions) -> (),
	},

	-- Picking things up and putting them somewhere. The host does the dragging; the script is told
	-- what happened.
	--
	-- local note = h.canvas.text({ text = "drag me", at = h.point(300, 300), background = "yellow" })
	-- h.interact.grab(note, { on_drop = function(item, at) print(at.x, at.y) end })
	interact: {
		-- Lets an item be picked up, until the handle is removed. The default gesture is a pinch.
		grab: (item: Item, opts: GrabOptions?) -> Handle,
		-- Makes a place where held items can be dropped.
		--
		-- local bin = h.canvas.shape({ kind = "rect", at = h.point(100, 100), size = 160 })
		-- h.interact.target(bin, { on_drop = function(item) item:remove() end })
		target: (region: RegionLike, opts: TargetOptions?) -> Handle,
		-- The item of this package that the hand holds, or nil.
		held: (hand: HandName) -> Item?,
	},

	-- `h.flow(name, opts, fn)` or `h.flow(name, fn)` declares a flow: a function that may take its
	-- time and wait for things, one step after another. `fn(p, e)` gets the process and the event
	-- that started it. When the process ends, everything it made is removed.
	--
	-- h.flow("count", { trigger = h.gesture.pose({ is = "peace" }):hold(0.5) }, function(p, e)
	-- local label = h.canvas.text({ text = "3", at = e.point })
	-- for n = 2, 1, -1 do
	-- p:sleep(1)
	-- label:set({ text = n })
	-- end
	-- end)
	flow: (name: string, opts: FlowOptions | FlowFn, fn: FlowFn?) -> Flow,

	-- The microphone and sounds.
	--
	-- h.flow("echo", { trigger = h.gesture.pose({ is = "peace" }):hold(0.5) }, function(p)
	-- 	local rec = h.audio.record({ max = 5 })
	-- 	p:wait(rec.done)
	-- 	h.audio.play({ clip = rec:stop() })
	-- end)
	audio: {
		-- Starts recording. handOs shows that the microphone is on. Not at the top level.
		-- Needs audio.record.
		record: (opts: RecordOptions?) -> Recording,
		-- Plays a note or a recording. Not at the top level. Needs audio.play. When a flow is
		-- cancelled or fails, its recordings stop and its notes ring out.
		--
		-- h.on(h.gesture.pinch(), function() h.audio.play({ note = "E♭5", voice = "bell" }) end)
		play: (opts: PlayOptions) -> (),
	},

	-- A provider: a program named under `providers:` in handos.yaml, such as speech to text or a
	-- language model.
	--
	-- h.on(h.gesture.pose({ is = "thumb_up" }):hold(0.5), function()
	-- 	local reply = h.provider("llm"):call("complete", { prompt = "say hello" })
	-- 	h.log.info(reply)
	-- end)
	provider: (name: string) -> Provider,

	-- Requests over the network.
	--
	-- h.on_ready(function()
	-- 	local r = h.http.request({ url = "https://example.com/api" })
	-- 	if r.status == 200 then print(r.body) end
	-- end)
	http: {
		-- Waits. An answer with an error status is not an error; no answer raises "http_error" or
		-- "timeout". Needs net:<host>.
		request: (opts: HttpOptions) -> HttpResponse,
	},

	-- JSON.
	--
	-- local text = h.json.encode({ name = "air", strings = { 1, 2 } })
	json: {
		-- Raises for values that have no JSON form, such as functions and points.
		encode: (value: any) -> string,
		-- A `null` in an object becomes nil; in a list it becomes `h.json.null`.
		decode: (text: string) -> any,
		-- Stands for `null` in a list.
		null: any,
	},

	-- Small values that survive restarts, kept apart for every package, 1 MiB each.
	--
	-- h.on(h.gesture.pinch(), function()
	-- 	h.store.set("count", (h.store.get("count") or 0) + 1)
	-- end)
	store: {
		-- What was stored under `key`, or nil.
		get: (key: string) -> any,
		-- Stores a value that can become JSON; nil removes it. Not at the top level.
		set: (key: string, value: any) -> (),
		-- Removes a key. Not at the top level.
		delete: (key: string) -> (),
	},

	-- A secret from secrets.yaml or from the environment variable HANDOS_SECRET_<NAME>, or nil.
	-- Needs secret:<name>.
	secret: (name: string) -> string?,

	-- Modes: which bindings are live. "default" and "sleep" always exist. A binding in mode "any"
	-- is live in every mode but "sleep".
	--
	-- h.mode.define("music", { badge = "♪" })
	-- h.on(h.gesture.pose({ is = "peace" }):hold(0.5), function() h.mode.set("music") end)
	-- h.on(h.gesture.pinch(), function() h.audio.play({ note = 60 }) end, { mode = "music" })
	mode: {
		-- Declares a mode. It cannot be called "any".
		define: (name: string, opts: ModeOptions?) -> (),
		-- Replaces the base mode. Not at the top level.
		set: (name: string) -> (),
		-- Puts a mode on top, until `:pop()`. Not at the top level.
		push: (name: string) -> PushedMode,
		-- The name of the topmost mode.
		current: () -> string,
		-- Switches to "sleep". Not at the top level.
		sleep: (...any) -> (),
		-- Goes back from "sleep" to the mode before. Not at the top level.
		wake: (...any) -> (),
	},

	-- Calls `fn` once, after `seconds`.
	--
	-- h.after(1.5, function() h.notify("ready") end)
	after: (seconds: number, fn: () -> ...any) -> Handle,

	-- Calls `fn` every `seconds`, at least 0.005. A turn is skipped while the last one still waits.
	--
	-- local tick = h.every(60, function() h.notify("stretch") end)
	every: (seconds: number, fn: () -> ...any) -> Handle,

	-- Calls `fn` once, when the script has loaded and may act.
	on_ready: (fn: () -> ...any) -> (),

	-- Seconds from a clock that only goes forwards. It says nothing about the time of day.
	time: () -> number,

	-- Lines for `handos logs`. `print` is `h.log.info`.
	log: {
		-- For looking into a problem.
		debug: (...any) -> (),
		-- What happened.
		info: (...any) -> (),
		-- Something is not as it should be.
		warn: (...any) -> (),
		-- Something failed.
		error: (...any) -> (),
	},

	-- Shows a short message on screen.
	--
	-- h.notify("saved", { level = "info" })
	notify: (text: string, opts: NotifyOptions?) -> (),

	-- The package's `config:` from handos.yaml; read-only.
	config: { [string]: any },

	-- Whether this package may use a capability, such as "net:example.com".
	can: (capability: string) -> boolean,

	-- What the desktop underneath can do.
	backend: {
		-- Features are "overlay", "pointer.absolute", "keyboard.unicode", "clipboard",
		-- "capture.region", "windows.geometry" and "windows.focus".
		supports: (feature: string) -> boolean,
	},

	-- The version of handOs.
	version: string,
	-- The version of this API. It rises only when a function changes incompatibly.
	api: number,

	-- The standard library: ready-made behaviour and widgets, written in Luau on top of this API.
	-- `handos api --std <name>` prints a module, to copy into `modules/` and change.
	--
	-- h.std.setup({ pointer = { hand = "left" }, draw = true })
	std: {
		-- Sets up the usual behaviour. `true` is a part with its defaults, `false` leaves it out.
		setup: (opts: SetupOptions?) -> (),
		-- `opts` over `defaults`; an option that has no default is an error. `call` is the name the
		-- message uses.
		options: (call: string, opts: any, defaults: { [string]: any }) -> any,
		-- The hand as a mouse, with its palm towards the camera: pinch to click, hold to drag,
		-- middle finger to right click and, held, to scroll.
		pointer: {
			setup: (opts: PointerSetup?) -> (),
		},
		-- Waking and sleeping by hand: an open palm held still with the fingers up wakes, a fist or
		-- an empty picture sleeps.
		clutch: {
			setup: (opts: ClutchSetup?) -> (),
		},
		-- Picking up items, typing them with a double pinch and shaking them away.
		items: {
			-- Makes every item with a tag grabbable.
			setup: (opts: ItemsSetup?) -> (),
			-- Makes one item grabbable; with `insert`, a double pinch types it.
			adopt: (item: Item, opts: AdoptOptions?) -> Handle,
			-- Waits. Types an item's text, or pastes its picture, into what lies under it.
			-- Needs input.keyboard and input.pointer; for a picture also the clipboard.
			insert: (item: Item) -> (),
		},
		-- Drawing: a peace sign starts and stops, a pinch is the pen, a shake wipes.
		draw: {
			setup: (opts: DrawSetup?) -> (),
		},
		-- The widgets, which are also in `h.std` itself. Each returns one group item.
		widgets: {
			spinner: (opts: SpinnerOptions?) -> Item,
			ring: (opts: RingOptions?) -> Item,
			waveform: (opts: WaveformOptions?) -> Item,
			note: (opts: NoteOptions?) -> Item,
		},
		-- A ring that turns while something takes its time.
		--
		-- local busy = h.std.spinner({ at = h.hand.right.palm.center })
		spinner: (opts: SpinnerOptions?) -> Item,
		-- A ring that shows a number from 0 to 1.
		ring: (opts: RingOptions?) -> Item,
		-- Bars that move with a level, such as a recording's.
		waveform: (opts: WaveformOptions?) -> Item,
		-- A slip of paper that can be picked up.
		note: (opts: NoteOptions?) -> Item,
		-- Listening to somebody, in flows. The first argument is the flow's process.
		voice: {
			-- Waits. Records until a gesture in `stop` or `max` seconds. Needs audio.record.
			record: (p: Process, opts: VoiceOptions?) -> Audio,
			-- Waits. What was said, as text. Needs provider:<name>.
			transcribe: (audio: Audio, opts: VoiceOptions?) -> string,
			-- Waits. Both, with a waveform and a spinner at `at`.
			dictate: (p: Process, opts: VoiceOptions?) -> string,
		},
		-- Notes by name, number and scale. Numbers are MIDI numbers: 60 is C4, 69 is A4.
		--
		-- local notes = h.std.music.scale("C", "minor_pentatonic", "C4", "C6")
		-- h.on(h.gesture.pinch(), function() h.audio.play({ note = notes[1] }) end)
		music: {
			-- 75 is "E♭5".
			name: (number: number) -> string,
			-- "E♭5" is 75; a number is returned as it is. Raises for anything else.
			number: (note: string | number) -> number,
			-- The notes of a scale from `low` to `high`. The kinds are "major", "minor",
			-- "major_pentatonic", "minor_pentatonic" and "chromatic".
			scale: ((root: string, kind: ScaleKind, low: string | number, high: string | number)
				-> { number }),
		},
	},
}

-- Gestures and bindings.

-- A gesture. It never changes: every method returns a new one.
declare extern type Trigger with
	-- The same gesture, once it has lasted `seconds`. A ring shows the time passing. Holds and
	-- taps made from the same trigger exclude each other: once it is held, it is not a tap.
	--
	-- local pinch = h.gesture.pinch({ hand = h.hand.right })
	-- local function up() h.desktop.pointer.up() end
	-- h.on(pinch:hold(0.3), {
	-- 	began = function() h.desktop.pointer.down() end,
	-- 	ended = up,
	-- 	cancelled = up,
	-- })
	function hold(self, seconds: number, opts: HoldOptions?): Trigger
	-- Fires once when the gesture ends within `max` seconds (default 0.4) and has hardly moved.
	function tap(self, max: (number | TapOptions)?): Trigger
	-- Fires on a second tap that begins within `gap` seconds (default 0.4) after the first.
	function double_tap(self, gap: (number | DoubleTapOptions)?): Trigger
	-- Cannot begin again for this many seconds after it ended.
	function cooldown(self, seconds: number): Trigger
	-- When two gestures compete for a hand, the higher number wins. The default is 0.
	function priority(self, priority: number): Trigger
	-- What the gesture takes for itself while it lasts, in place of the default: "hand:left",
	-- "pinch:any:index", "pointer" or "keyboard", with "left", "right" or "any" and any finger.
	function claims(self, ...: string | { string }): Trigger
end

export type OnOptions = {
	-- The mode the binding is live in. Default "default".
	mode: string?,
	-- When two gestures compete for a hand, the higher number wins. Default 0.
	priority: number?,
}

-- What to call in each phase of a gesture. At least one is needed.
export type Handlers = {
	-- The gesture began.
	began: ((e: Event) -> ...any)?,
	-- It moved. Called at most once a camera frame, and not while the last call still waits.
	changed: ((e: Event) -> ...any)?,
	-- It ended as it should.
	ended: ((e: Event) -> ...any)?,
	-- It was interrupted: the hand was lost, or something else took over. Undo here what
	-- `began` did.
	cancelled: ((e: Event) -> ...any)?,
	-- Only for a gesture that happens in an instant: taps, swipes, shakes and crossings.
	fired: ((e: Event) -> ...any)?,
}

export type Phase = "began" | "changed" | "ended" | "cancelled" | "fired"
export type Direction = "left" | "right" | "up" | "down"

-- What happened.
export type Event = {
	phase: Phase,
	-- The hand that did it; nil if the gesture names no hand, as with `near` and `inside`.
	hand: Hand?,
	-- Where it happens now.
	point: Position,
	-- Where it began.
	origin: Position,
	-- How sure the recogniser is, from 0 to 1.
	score: number,
	-- When, on the clock of `h.time`.
	t: number,
	-- Seconds since it began.
	duration: number,
	-- Of a swipe.
	direction: Direction?,
	-- Of a crossing: the finger that crossed.
	finger: FingerName?,
	-- Of a crossing: where on the line, from 0 at its first end to 1 at its second.
	along: number?,
	-- Of a crossing: how fast, in hu per second.
	speed: number?,
	-- Of a crossing: the side the finger ended on. For a line drawn from left to right, 1 is
	-- below it and -1 above.
	side: number?,
}

-- What `h.on`, a timer and the others return.
declare extern type Handle with
	id: number
	-- Undoes the registration.
	function remove(self): ()
	-- The same as `remove`.
	function cancel(self): ()
end

export type PinchOptions = {
	-- Default `h.hand.any`.
	hand: HandSel?,
	-- The finger the thumb meets. Default "index".
	finger: FingerName?,
	-- Pinch strength, 0 to 1, at which it begins. Default 0.75.
	enter: number?,
	-- Pinch strength at which it ends. Default 0.45. Not above `enter`.
	exit: number?,
}

export type NearOptions = {
	a: PointLike,
	b: PointLike,
	-- Distance in hu, measured by the hand of `b`. Default 0.35.
	within: number?,
}

-- In a fist the thumb is in, across the folded fingers; in a thumb_up it sticks out.
export type PoseName = "open" | "fist" | "point" | "peace" | "thumb_up"

export type PoseOptions = {
	-- Default `h.hand.any`.
	hand: HandSel?,
	is: PoseName,
	-- Score, 0 to 1, at which it begins. Default 0.7.
	enter: number?,
	-- Score at which it ends. Default 0.5. Not above `enter`.
	exit: number?,
}

export type FacingOptions = {
	-- Default `h.hand.any`.
	hand: HandSel?,
	-- Which side the camera sees. Default "palm".
	side: ("palm" | "back")?,
	-- Score, 0 to 1, at which it begins. Default 0.75.
	enter: number?,
	-- Score at which it ends. Default 0.6. Not above `enter`.
	exit: number?,
}

export type ExtendedOptions = {
	-- Default `h.hand.any`.
	hand: HandSel?,
	fingers: { FingerName },
	-- "curled": the other fingers must be bent. Default "any".
	others: ("curled" | "any")?,
	-- Score, 0 to 1, at which it begins. Default 0.7.
	enter: number?,
	-- Score at which it ends. Default 0.5. Not above `enter`.
	exit: number?,
}

export type MotionOptions = {
	-- A shake is three turns of 0.4 hu or more within 0.6 s, and one shake however long it goes on.
	-- A swipe is 2 hu or more within 0.3 s.
	kind: "shake" | "swipe",
	-- Default `h.hand.any`.
	hand: HandSel?,
	-- Of a shake only. Default: either.
	axis: ("x" | "y")?,
	-- Of a swipe only. Default: any.
	direction: Direction?,
}

export type CrossOptions = {
	-- A string or line item, or its two ends.
	line: Item | Path,
	-- Default `h.hand.any`.
	hand: HandSel?,
	-- Which fingertips count, as in `{ "index", "middle" }`. Default `{ "index" }`.
	fingers: ({ string } | string)?,
	-- How fast the tip must cross, in hu per second. Default 1.5.
	min_speed: number?,
}

export type InsideOptions = {
	point: PointLike,
	region: RegionLike,
}

export type PresentOptions = {
	-- Default `h.hand.any`.
	hand: HandSel?,
}

export type ThresholdOptions = {
	-- Score, 0 to 1, at which it begins. Default 0.7.
	enter: number?,
	-- Score at which it ends. Default 0.5. Not above `enter`.
	exit: number?,
}

export type HoldOptions = {
	-- Also begins as soon as the hand has moved this far, in hu: a drag. Default: never.
	or_move: number?,
	-- The hand has to keep still: when it has moved further than this, in hu, the time begins
	-- anew. Good for pointing at something for a while. Default: it may move.
	still: number?,
	-- Whether to draw the ring that fills while it counts. Default true.
	ring: boolean?,
}

export type TapOptions = {
	-- The longest a tap may last, in seconds. Default 0.4.
	max: number?,
}

export type DoubleTapOptions = {
	-- The longest pause between the two taps, in seconds. Default 0.4.
	gap: number?,
}

-- Hands and signals.

-- The other part of `h.point`.
export type PointOutput = {
	-- A point at a fraction of a screen: 0, 0 is the top left and 1, 1 the bottom right. Without
	-- a name it is the screen the hands reach.
	output: (((fx: number, fy: number) -> Point)
		& ((name: string?, fx: number, fy: number) -> Point)),
}

export type FingerName = "thumb" | "index" | "middle" | "ring" | "pinky"
-- A hand in a gesture.
export type HandSel = Hand | AnyHand | "left" | "right" | "any"
-- One definite hand.
export type HandName = Hand | "left" | "right"

-- `h.hand.left` or `h.hand.right`.
declare extern type Hand with
	side: "left" | "right"
	wrist: Point
	-- The middle of the palm.
	palm: Palm
	-- Where the hand points: between the thumb, index and middle tips, held still while they
	-- pinch. Good for a pointer.
	aim: Point
	thumb: Thumb
	index: LongFinger
	middle: LongFinger
	ring: LongFinger
	pinky: LongFinger
	-- The five, thumb first.
	fingers: { Finger }
	-- 0 with the palm to the camera, 1 with the back of the hand to it.
	facing: Number
	-- Radians: 0 with the fingers up, positive leaning right.
	roll: Number
	-- 1 while the hand is seen, 0.5 while its position is only guessed, 0 when it is gone.
	quality: Number
	-- True while the hand is seen or guessed.
	visible: Boolean
	-- The same hand with position, turn and size taken out: for rules about its shape only.
	-- Its points are not places on the screen.
	align: AlignedHand
	-- The pinch of the thumb with a finger.
	--
	-- local p = h.hand.right:pinch("index")
	-- h.canvas.shape({ kind = "ellipse", at = p.point, size = p.strength:remap(0, 1, 4, 40) })
	function pinch(self, finger: FingerName): HandPinch
	-- The shape the hand makes now, "other" if none is it, and how sure that is, 0 to 1. Both are
	-- nil while the hand cannot be seen.
	function pose(self): (string?, number?)
end

-- `h.hand.any`.
declare extern type AnyHand with
	side: "any"
end

declare extern type Palm with
	center: Point
end

declare extern type Finger with
	name: FingerName
	tip: Point
	-- The knuckle at the palm.
	mcp: Point
	-- 0 bent, 1 straight.
	extension: Number
end

declare extern type LongFinger extends Finger with
	-- The joint next to the tip.
	dip: Point
	-- The middle joint.
	pip: Point
end

declare extern type Thumb extends Finger with
	-- The joint next to the tip.
	ip: Point
	-- The joint at the wrist.
	cmc: Point
end

export type HandPinch = {
	-- 0 with the tips apart, 1 closed.
	strength: Number,
	-- Halfway between the two tips.
	point: Point,
}

declare extern type AlignedHand with
	wrist: Point
	thumb: AlignedThumb
	index: AlignedLongFinger
	middle: AlignedLongFinger
	ring: AlignedLongFinger
	pinky: AlignedLongFinger
	-- The five, thumb first.
	fingers: { AlignedFinger }
end

declare extern type AlignedFinger with
	name: FingerName
	tip: Point
	mcp: Point
end

declare extern type AlignedLongFinger extends AlignedFinger with
	dip: Point
	pip: Point
end

declare extern type AlignedThumb extends AlignedFinger with
	ip: Point
	cmc: Point
end

-- A position that changes by itself. Where a point is wanted, an item (its centre) and `{ x, y }`
-- do as well.
declare extern type Point with
	-- Its x, as a number that changes with it.
	x: Number
	y: Number
	-- Where it is now; nil if it is nowhere, as when its hand is out of sight.
	function get(self): Position?
	-- Calls `fn` when the value changes, at most `hz` times a second (up to 60).
	function watch(self, hz: number, fn: (at: Position?) -> ...any): Handle
	-- The point moved by so many pixels.
	--
	-- local above = h.hand.right.index.tip:offset(0, -40)
	function offset(self, dx: NumberLike, dy: NumberLike): Point
	-- Follows the point with a lag of about `tau` seconds, which takes out jitter.
	function smooth(self, tau: number): Point
end

-- A number that changes by itself. Where one is wanted, a plain number does as well.
declare extern type Number with
	-- Its value now; nil if it has none.
	function get(self): number?
	-- Calls `fn` when the value changes, at most `hz` times a second (up to 60).
	function watch(self, hz: number, fn: (value: number?) -> ...any): Handle
	-- Multiplied by `k`.
	function scale(self, k: number): Number
	-- Kept between `lo` and `hi`.
	function clamp(self, lo: number, hi: number): Number
	-- Maps the range `from_a` to `from_b` onto `to_a` to `to_b`, without clamping.
	function remap(self, from_a: number, from_b: number, to_a: number, to_b: number): Number
end

-- True or false, changing by itself.
declare extern type Boolean with
	function get(self): boolean
	-- Calls `fn` when the value changes, at most `hz` times a second (up to 60).
	function watch(self, hz: number, fn: (value: boolean) -> ...any): Handle
end

-- A place as it was at one moment. It also works as a fixed point.
export type Position = {
	x: number,
	y: number,
	-- Itself.
	get: (self: Position) -> Position,
	-- A point so many pixels from here.
	offset: (self: Position, dx: NumberLike, dy: NumberLike) -> Point,
	-- A point that follows this one with a lag of about `tau` seconds.
	smooth: (self: Position, tau: number) -> Point,
}

export type PointLike = Point | Item | { number } | { x: number, y: number }
-- `PointLike`s in a row, of one kind or several. Only running the script finds a wrong one.
export type Path = { any }
export type NumberLike = number | Number
export type BooleanLike = boolean | Boolean

export type SpringOptions = {
	-- How hard it pulls. Default 220.
	stiffness: number?,
	-- How much it slows down. Default 26.
	damping: number?,
}

-- The desktop.

export type MouseButton = "left" | "right" | "middle"

export type FollowOptions = {
	-- The mode in which the pointer follows. Default "default".
	mode: string?,
}

export type ClickOptions = {
	-- Moves there first. Default: where the pointer is.
	at: PointLike?,
	-- 1 to 3 clicks. Default 1.
	count: number?,
}

export type InsertTextOptions = {
	-- Clicks there first. Default: where the keyboard focus is.
	at: PointLike?,
	-- "type" keys the text in; "paste" goes through the clipboard, which gets back what was on it
	-- before once a program has taken the text. Default "type".
	method: ("type" | "paste")?,
}

export type InsertImageOptions = {
	-- Clicks there first. Default: where the keyboard focus is.
	at: PointLike?,
}

export type ScreenshotOptions = {
	-- The part to capture. Default: a whole output.
	region: RegionLike?,
	-- The name of an output, as in `h.desktop.outputs()`.
	output: string?,
}

export type ExecOptions = {
	-- Seconds before the program is stopped. Default 30, at most 600.
	timeout: number?,
}

export type ExecResult = {
	-- The exit code.
	code: number,
	stdout: string,
	stderr: string,
}

export type Window = {
	-- The compositor's name for it, which `h.desktop.focus` takes.
	id: string,
	title: string,
	-- The application.
	app: string,
	-- The screen it is on.
	output: string,
	focused: boolean,
	-- Its rectangle in pixels. All 0 on a desktop that does not tell where windows are, such as
	-- labwc; Hyprland, Sway and X11 do.
	x: number,
	y: number,
	width: number,
	height: number,
}

export type Output = {
	-- The connector, such as "eDP-1".
	name: string,
	-- The screen the hands reach.
	primary: boolean,
	x: number,
	y: number,
	width: number,
	height: number,
}

-- The canvas.

-- A rectangle in pixels: top left corner, width and height.
export type Rect = {
	x: number,
	y: number,
	width: number,
	height: number,
}

export type Circle = {
	center: PointLike,
	-- Pixels.
	radius: number,
}

-- An area: a stroke's `:region()`, an item (where it is now), a rectangle, `{ x, y, width,
-- height }` or a circle.
export type RegionLike = Region | Item | Rect | Circle | { number }

-- "#rgb", "#rrggbb", "#rrggbbaa", one of white, black, gray, red, orange, yellow, green, cyan,
-- blue, purple, pink and transparent, or channels from 0 to 1.
export type Color = string | { number } | { r: number, g: number, b: number, a: number? }

-- Two values: right and down in pixels, or width and height.
export type Pair = { NumberLike } | { number } | { Number }

-- Width and height in pixels, or one number for both.
export type Size = NumberLike | Pair

-- How an item follows its point: "rigid" (the default) stays on it; a spring swings after it,
-- with `stiffness` 220 and `damping` 26 unless given.
export type Follow = "rigid" | { stiffness: number?, damping: number? }

-- What every item understands, beside what is its own.
export type ItemProps = {
	-- The item's centre follows this point.
	at: PointLike?,
	-- Pixels added to `at`, as `{ x, y }`, each a number or a number signal. In a group: from the
	-- group's centre.
	offset: Pair?,
	follow: Follow?,
	-- Radians, clockwise, about the centre. Default 0.
	rotation: NumberLike?,
	-- Default 1.
	scale: NumberLike?,
	-- 0 to 1. Default 1.
	opacity: NumberLike?,
	-- Higher is on top. Default 0; skeletons are at -100.
	z: NumberLike?,
	-- Default true.
	visible: BooleanLike?,
	-- Where a pinch finds it: "bounds" (the default), a radius in pixels, or false for nowhere.
	hit: (number | "bounds" | false)?,
	-- Names to find it by.
	tags: ({ string } | string)?,
	-- While the hand it is anchored to is gone. Default "hide"; "hold" for strokes.
	on_anchor_lost: ("hide" | "hold" | "remove")?,
}

export type TextOptions = {
	-- At most 4096 characters.
	text: string | number,
	-- A font family. Default: the system's sans-serif.
	font: string?,
	-- Font size in pixels. Default 24.
	size: NumberLike?,
	-- Default white.
	color: Color?,
	-- The box behind the text. Default none.
	background: (Color | false)?,
	-- Pixels between the text and the edge of the box. Default 8.
	padding: number?,
	-- Corner radius of the box in pixels. Default 8.
	radius: NumberLike?,
	-- Wraps at this width in pixels.
	max_width: number?,
	-- Makes the box exactly this wide, whatever is in it, so that changing text keeps its left edge.
	width: number?,
	-- Where lines, and with `width` the text in its box, stand. Default "left".
	align: ("left" | "center" | "right")?,
	-- Anything; kept in `item.data`.
	data: any,
	-- And what every item understands, see `ItemProps`.
	at: PointLike?,
	offset: Pair?,
	follow: Follow?,
	rotation: NumberLike?,
	scale: NumberLike?,
	opacity: NumberLike?,
	z: NumberLike?,
	visible: BooleanLike?,
	hit: (number | "bounds" | false)?,
	tags: ({ string } | string)?,
	on_anchor_lost: ("hide" | "hold" | "remove")?,
}

export type ImageOptions = {
	-- A file, relative to the package's folder, or a picture from `h.desktop.screenshot`. Either
	-- this or `source` is needed.
	image: (string | Image)?,
	-- The same as `image`.
	source: (string | Image)?,
	-- Default: the picture's own size. A screenshot is as big as what it shows was.
	size: Size?,
	-- How the picture fills `size`: whole, cropped to fill, or stretched. Default "contain".
	fit: ("contain" | "cover" | "fill")?,
	-- Corner radius in pixels. Default 0.
	radius: NumberLike?,
	-- Anything; kept in `item.data`.
	data: any,
	-- And what every item understands, see `ItemProps`.
	at: PointLike?,
	offset: Pair?,
	follow: Follow?,
	rotation: NumberLike?,
	scale: NumberLike?,
	opacity: NumberLike?,
	z: NumberLike?,
	visible: BooleanLike?,
	hit: (number | "bounds" | false)?,
	tags: ({ string } | string)?,
	on_anchor_lost: ("hide" | "hold" | "remove")?,
}

-- A shape with neither `fill` nor `stroke` gets a white outline.
export type ShapeOptions = {
	kind: "rect" | "ellipse" | "line" | "polyline",
	-- Width and height. Needed for "rect" and "ellipse".
	size: Size?,
	-- Needed for "line" (two) and "polyline" (two or more, at most 4096). With `at`, a `{ x, y }`
	-- pair is measured from it; a point or an item is where it is.
	points: Path?,
	-- Not for "line". Default none.
	fill: (Color | false)?,
	-- The outline, or the line itself.
	stroke: (Color | false)?,
	-- Pixels. Default 2.
	stroke_width: NumberLike?,
	-- How many pixels a glow reaches around it. Default 0.
	glow: NumberLike?,
	-- "rect" only: corner radius in pixels. Default 0.
	radius: NumberLike?,
	-- "ellipse" only: how much of the outline is drawn, 0 to 1, clockwise from the top. Default 1.
	sweep: NumberLike?,
	-- Anything; kept in `item.data`.
	data: any,
	-- And what every item understands, see `ItemProps`.
	at: PointLike?,
	offset: Pair?,
	follow: Follow?,
	rotation: NumberLike?,
	scale: NumberLike?,
	opacity: NumberLike?,
	z: NumberLike?,
	visible: BooleanLike?,
	hit: (number | "bounds" | false)?,
	tags: ({ string } | string)?,
	on_anchor_lost: ("hide" | "hold" | "remove")?,
}

export type StrokeOptions = {
	-- The pen: the path grows where this point goes.
	from: PointLike,
	-- Line width in pixels. Default 4.
	width: NumberLike?,
	-- Default white.
	color: Color?,
	-- How many pixels a glow reaches. Default 0.
	glow: NumberLike?,
	-- 0 to 1: how much jitter is taken out. Default 0.5.
	smoothing: number?,
	-- Anything; kept in `item.data`.
	data: any,
	-- And what every item understands, see `ItemProps`.
	at: PointLike?,
	offset: Pair?,
	follow: Follow?,
	rotation: NumberLike?,
	scale: NumberLike?,
	opacity: NumberLike?,
	z: NumberLike?,
	visible: BooleanLike?,
	hit: (number | "bounds" | false)?,
	tags: ({ string } | string)?,
	on_anchor_lost: ("hide" | "hold" | "remove")?,
}

export type StringOptions = {
	-- One end.
	from: PointLike,
	-- The other.
	to: PointLike,
	-- Line width in pixels. Default 3.
	width: NumberLike?,
	-- Default a light blue.
	color: Color?,
	-- How many pixels a glow reaches. Default 14.
	glow: NumberLike?,
	-- Anything; kept in `item.data`.
	data: any,
	-- And what every item understands, see `ItemProps`.
	at: PointLike?,
	offset: Pair?,
	follow: Follow?,
	rotation: NumberLike?,
	scale: NumberLike?,
	opacity: NumberLike?,
	z: NumberLike?,
	visible: BooleanLike?,
	hit: (number | "bounds" | false)?,
	tags: ({ string } | string)?,
	on_anchor_lost: ("hide" | "hold" | "remove")?,
}

export type GroupOptions = {
	-- The items inside. Their `offset` places them around the group's centre.
	children: { Item }?,
	-- Anything; kept in `item.data`.
	data: any,
	-- And what every item understands, see `ItemProps`.
	at: PointLike?,
	offset: Pair?,
	follow: Follow?,
	rotation: NumberLike?,
	scale: NumberLike?,
	opacity: NumberLike?,
	z: NumberLike?,
	visible: BooleanLike?,
	hit: (number | "bounds" | false)?,
	tags: ({ string } | string)?,
	on_anchor_lost: ("hide" | "hold" | "remove")?,
}

-- What `item:set` and `item:animate` change. An item takes only what its kind has; see the
-- options of the function that made it for units and defaults.
export type SetOptions = {
	text: (string | number)?,
	font: string?,
	size: Size?,
	color: Color?,
	background: (Color | false)?,
	padding: number?,
	radius: NumberLike?,
	max_width: number?,
	align: ("left" | "center" | "right")?,
	image: (string | Image)?,
	source: (string | Image)?,
	fit: ("contain" | "cover" | "fill")?,
	points: Path?,
	fill: (Color | false)?,
	stroke: (Color | false)?,
	stroke_width: NumberLike?,
	sweep: NumberLike?,
	from: PointLike?,
	to: PointLike?,
	width: NumberLike?,
	glow: NumberLike?,
	smoothing: number?,
	children: { Item }?,
	-- Of a skeleton: the rim that keeps it visible on any background.
	outline: (Color | false)?,
	-- Of a skeleton: false, a colour, or a colour and a radius in pixels (default 4).
	joints: (Color | { color: Color, radius: number? } | false)?,
	-- And what every item understands, see `ItemProps`.
	at: PointLike?,
	offset: Pair?,
	follow: Follow?,
	rotation: NumberLike?,
	scale: NumberLike?,
	opacity: NumberLike?,
	z: NumberLike?,
	visible: BooleanLike?,
	hit: (number | "bounds" | false)?,
	tags: ({ string } | string)?,
	on_anchor_lost: ("hide" | "hold" | "remove")?,
}

export type Easing = "linear" | "in" | "out" | "in_out"

export type AnimateOptions = {
	-- What to change.
	props: SetOptions?,
	-- Seconds.
	duration: number,
	-- Default "out".
	easing: Easing?,
}

export type RemoveOptions = {
	-- Seconds to fade out. Default 0.
	fade: number?,
}

export type ItemKind = ("text" | "image" | "rect" | "ellipse" | "line" | "polyline" | "stroke"
	| "group" | "skeleton" | "string")

-- Something on the canvas. Where a point is wanted it stands for its centre. After it is removed,
-- its methods do nothing.
declare extern type Item with
	id: number
	kind: ItemKind
	-- Yours: a table unless the item was made with something else as `data`.
	data: any
	-- Changes properties at once.
	function set(self, props: SetOptions): Item
	-- Moves numbers and colours to new values over `duration` seconds.
	--
	-- label:animate({ opacity = 0, scale = 1.5 }, 0.3, "out")
	function animate(self, props: SetOptions, duration: number, easing: Easing?): Item
	-- The same with one table.
	function animate(self, opts: AnimateOptions): Item
	-- Takes it off the canvas, fading for so many seconds (default 0).
	function remove(self, fade: (number | RemoveOptions)?): ()
	-- Its centre, as a point that moves with it.
	function position(self): Point
	-- Its rectangle as last drawn; nil before it was drawn.
	function bounds(self): Rect?
	-- False once it has been removed.
	function exists(self): boolean
	-- Its text or its picture, or nil.
	function content(self): (string | Image)?
	-- Strokes only: the path stops growing.
	function finish(self): ()
	-- Strokes only: whether the end came back to within `tolerance` pixels (default 40) of the
	-- start.
	function closed(self, tolerance: number?): boolean
	-- Strokes only: the area inside the path; nil if it has fewer than three points.
	function region(self): Region?
	-- Strings only: sets it vibrating. `at` is where along it, 0 to 1 (default 0.5); `strength` is
	-- 0 to 1 (default 0.7).
	function pluck(self, at: number?, strength: number?): ()
	-- Not part of this version: raises "unsupported". Use `h.store`.
	function persist(self): ()
end

-- The area inside a closed stroke.
declare extern type Region with
end

-- A picture: a screenshot, a file or the clipboard.
declare extern type Image with
	-- Pixels.
	width: number
	height: number
end

export type FindOptions = {
	tag: string,
}

export type BurstOptions = {
	at: PointLike,
	-- Default white.
	color: Color?,
	-- How many sparks. Default 24, at most 300.
	count: number?,
	-- Pixels per second at the start. Default 260.
	speed: number?,
	-- Seconds until the last has faded. Default 0.8, at most 10.
	life: number?,
	-- Radius of the largest spark in pixels. Default 4.
	size: number?,
	-- Pixels per second squared, downwards. Default 300.
	gravity: number?,
}

export type FeedbackOptions = {
	-- The dot between the fingers as they close. Left as it is if not given.
	pinch_dot: boolean?,
	-- The ring that fills during a `:hold`.
	hold_ring: boolean?,
	-- The mark on what can be picked up.
	hover: boolean?,
	-- The small hands in the bottom corners.
	hands: boolean?,
}

-- Interaction.

export type GrabOptions = {
	-- The gesture that holds it; it must be one that lasts. Default a pinch with the index finger.
	by: Trigger?,
	-- How near a hand must be for the item to show that it can be taken, in hu. Default 0.6.
	hover_radius: number?,
	-- How near the gesture must begin, in hu. Default 0.4.
	grab_radius: number?,
	-- For an item that sits on an anchor: it has to be pulled off, by `distance` hu (default 1.0)
	-- or faster than `speed` hu per second (default 8). `true` uses the defaults. Default false:
	-- it comes at once.
	detach: (boolean | { distance: number?, speed: number? })?,
	-- How much of the pull it follows before it comes off, 0 to 1. Default 0.35.
	compliance: number?,
	-- What is drawn between it and its anchor meanwhile. Default "slime".
	tether: ("slime" | "line" | "none")?,
	-- Seconds a held item waits for a hand that was lost. Default 0.3.
	grace: number?,
	-- A hand came near (`on` true) or left.
	on_hover: ((item: Item, on: boolean, hand: Hand) -> ...any)?,
	on_grab: ((item: Item, hand: Hand) -> ...any)?,
	-- It came off its anchor.
	on_detach: ((item: Item, hand: Hand) -> ...any)?,
	-- It was let go. `target` is what was given to `h.interact.target`, if it landed on one.
	on_drop: ((item: Item, at: Position, target: any) -> ...any)?,
	-- The hand was lost and did not come back.
	on_cancel: ((item: Item, hand: Hand) -> ...any)?,
}

export type TargetOptions = {
	-- Which items it takes: those with one of these tags, or those the function says yes to. The
	-- function cannot wait. Default: all.
	accepts: ({ string } | string | ((item: Item) -> boolean))?,
	-- A held item it takes is over it.
	on_enter: ((item: Item) -> ...any)?,
	on_leave: ((item: Item) -> ...any)?,
	-- An item was let go on it.
	on_drop: ((item: Item, at: Position) -> ...any)?,
}

-- Flows.

export type FlowFn = (p: Process, e: any) -> ...any

export type FlowOptions = {
	-- Starts a process when it begins or fires. Default: only `flow:start` does.
	trigger: Trigger?,
	-- The mode in which the trigger is live. Default "default".
	mode: string?,
	-- While a process runs: "single" ignores the trigger, "restart" cancels the old one,
	-- "parallel" allows up to 16. Default "single".
	concurrency: ("single" | "restart" | "parallel")?,
	-- Seconds after which a process is cancelled. Default: none.
	timeout: number?,
	-- What going to sleep does to a process. Default "cancel". One that is kept can neither
	-- click nor type until handOs is awake again.
	on_sleep: ("cancel" | "keep")?,
}

declare extern type Flow with
	id: number
	name: string
	-- Starts a process, which gets `e` as its second argument. Nil if `concurrency` does not allow
	-- another one. Not at the top level.
	function start(self, e: any): Process?
	-- Removes the trigger. Running processes go on, and `start` still works.
	function remove(self): ()
	-- The same as `remove`.
	function cancel(self): ()
end

export type WaitOptions = {
	-- Seconds to wait at most.
	timeout: number?,
	-- For a gesture: the phase to wait for. Default: that it begins or fires. Waiting for "ended"
	-- also returns when it is cancelled. It takes a gesture that is still under way; to go on at
	-- once when it is over already, wait for `h.gesture.none({ gesture })`.
	phase: ("began" | "changed" | "ended" | "cancelled")?,
}

-- One run of a flow. The methods that wait work only inside its own flow function.
declare extern type Process with
	-- Its number, as `handos inspect` shows it.
	process: number
	-- The name of its flow.
	name: string
	-- Waits for a gesture, for so many seconds or for something like `rec.done`. Returns the
	-- event of the gesture or the value; nil and "timeout" if `timeout` came first.
	--
	-- h.flow("ask", { trigger = h.gesture.pose({ is = "thumb_up" }) }, function(p)
	-- 	local e, why = p:wait(h.gesture.pinch(), { timeout = 10 })
	-- 	h.log.info(e, why)
	-- end)
	function wait(self, x: Trigger | number | Awaitable, opts: WaitOptions?): (any, string?)
	-- Waits for the first of several, given as a list with `timeout` and `phase` in the same
	-- table. Returns its place in the list and its value, or nil and "timeout".
	--
	-- h.flow("choose", { trigger = h.gesture.pose({ is = "open" }) }, function(p)
	-- 	local fist = h.gesture.pose({ is = "fist" })
	-- 	local which = p:wait_any({ h.gesture.pinch(), fist, timeout = 20 })
	-- 	h.log.info(which)
	-- end)
	function wait_any(self, list: { [any]: any }): (number?, any)
	-- Waits.
	function sleep(self, seconds: number): ()
	-- Runs `fn` beside the process; it is cancelled with it. At most 1000 at a time.
	function spawn(self, fn: () -> ...any): Awaitable
	-- Takes resources until the process ends, so that no other gesture uses them: "hand:left",
	-- "pinch:right:index", "pointer" or "keyboard". The hand must be named.
	function claim(self, ...: string | { string }): ()
	-- Pushes a mode until the process ends.
	function push_mode(self, name: string): PushedMode
	-- Names the current step for `handos inspect`.
	function state(self, label: string): ()
	-- Lets an item the process made stay after it ends.
	function detach(self, item: Item): ()
	-- Runs `fn` when the process ends for any reason, the last registered first. It cannot wait.
	function on_cleanup(self, fn: () -> ...any): ()
	-- Ends the process.
	function cancel(self): ()
	-- False once it has ended.
	function alive(self): boolean
end

-- Something a flow can wait for: the end of a recording or of a spawned function.
declare extern type Awaitable with
	-- Waits. Returns what the spawned function returned.
	function join(self): any
end

declare extern type PushedMode with
	id: number
	-- Takes the mode off again.
	function pop(self): ()
	-- The same as `pop`.
	function remove(self): ()
	-- The same as `pop`.
	function cancel(self): ()
end

-- Sound and services.

export type RecordOptions = {
	-- Longest recording in seconds. Default 15.
	max: number?,
	-- Samples per second, 8000 to 48000. Default 16000.
	sample_rate: number?,
}

declare extern type Recording with
	id: number
	-- How loud it is now, 0 to 1.
	level: Number
	-- Seconds recorded.
	elapsed: Number
	-- Over when the recording stops by itself or `stop` is called.
	done: Awaitable
	-- Ends the recording and returns it.
	function stop(self): Audio
	-- Ends it and throws it away.
	function cancel(self): ()
end

-- A recording.
declare extern type Audio with
	-- Seconds.
	duration: number
	-- Samples per second.
	sample_rate: number
end

-- Give `clip`, or `note`, or `pitch`. With `clip`, only `gain` counts beside it.
export type PlayOptions = {
	-- A recording to play.
	clip: Audio?,
	-- A name such as "C4" or "E♭5", or a MIDI number: 60 is C4.
	note: (string | number)?,
	-- Hz, in place of `note`.
	pitch: number?,
	-- How it sounds. Default "string", a plucked string.
	voice: ("string" | "bell" | "sine")?,
	-- Loudness, 0 to 1. Default 0.7, and 1 for a clip.
	gain: number?,
	-- -1 left to 1 right. Default 0.
	pan: number?,
	-- Seconds until a note has faded. Default 2.5.
	decay: number?,
	-- 0 dull to 1 bright. Default 0.5.
	bright: number?,
}

declare extern type Provider with
	name: string
	-- Waits. Calls a method and returns its answer. `params` must be able to become JSON;
	-- recordings and pictures may be in it. Needs provider:<name>.
	function call(self, method: string, params: any, opts: CallOptions?): any
	-- Not part of this version: raises "unsupported". Use `call`.
	function stream(self, method: string, params: any, on_chunk: (chunk: any) -> ()): ()
end

export type CallOptions = {
	-- Seconds to wait for the answer. Default 30, at most 600.
	timeout: number?,
}

export type HttpOptions = {
	-- An http or https address.
	url: string,
	-- Default "GET".
	method: string?,
	-- Names to strings or numbers.
	headers: { [string]: any }?,
	-- At most 16 MiB. See `h.json.encode`.
	body: string?,
	-- Seconds to wait for the answer. Default 30, at most 600.
	timeout: number?,
}

export type HttpResponse = {
	status: number,
	-- Names in lower case.
	headers: { [string]: string },
	body: string,
}

-- Modes and messages.

export type ModeOptions = {
	-- Hides the bindings of the modes under it. Default false.
	exclusive: boolean?,
	-- What the badge on screen says. Default: the name.
	badge: string?,
	-- Called when the mode becomes the topmost.
	on_enter: (() -> ...any)?,
	-- Called when it stops being it.
	on_exit: (() -> ...any)?,
}

export type NotifyOptions = {
	-- Default "info".
	level: ("info" | "warn" | "error")?,
}

-- The standard library.

export type SetupOptions = {
	-- Default true.
	pointer: (boolean | PointerSetup)?,
	-- Default true.
	clutch: (boolean | ClutchSetup)?,
	-- Default true.
	items: (boolean | ItemsSetup)?,
	-- Default false.
	draw: (boolean | DrawSetup)?,
}

export type PointerSetup = {
	-- The hand that is the mouse. Default `config.pointer.hand` in handos.yaml, or "right".
	hand: HandName?,
	-- Pixels scrolled per pixel the hand moves. Default `config.pointer.scroll_gain`, or 1.
	scroll_gain: number?,
	-- Middle-finger pinch is a right click. Default true.
	right_click: boolean?,
	-- A held middle-finger pinch scrolls. Default true.
	scroll: boolean?,
	-- It is also the mouse while the camera sees its back, as when it types, lifts a cup or
	-- touches your face. Default false.
	back: boolean?,
	-- Default "default".
	mode: string?,
}

export type ClutchSetup = {
	-- An open palm wakes. Default true, unless `config.clutch.wake` is "hotkey".
	wake: boolean?,
	-- A fist held for a second sleeps. Default true.
	sleep: boolean?,
	-- Seconds without hands before it sleeps, or false. Default 30.
	auto_sleep: (number | false)?,
}

export type ItemsSetup = {
	-- Which items to make grabbable. Default "grabbable".
	tag: string?,
	-- A double pinch types the item. Default true.
	insert: boolean?,
	-- A shake removes the item held. Default true.
	discard: boolean?,
}

export type AdoptOptions = {
	-- A double pinch types the item. Default true.
	insert: boolean?,
	-- And the options of `h.interact.grab`, see `GrabOptions`. `detach` is true unless given.
	by: Trigger?,
	hover_radius: number?,
	grab_radius: number?,
	detach: (boolean | { distance: number?, speed: number? })?,
	compliance: number?,
	tether: ("slime" | "line" | "none")?,
	grace: number?,
	on_hover: ((item: Item, on: boolean, hand: Hand) -> ...any)?,
	on_grab: ((item: Item, hand: Hand) -> ...any)?,
	on_detach: ((item: Item, hand: Hand) -> ...any)?,
	on_drop: ((item: Item, at: Position, target: any) -> ...any)?,
	on_cancel: ((item: Item, hand: Hand) -> ...any)?,
}

export type DrawSetup = {
	-- Default `h.hand.any`.
	hand: HandSel?,
	-- Default "#5cc7ff".
	color: Color?,
	-- Line width in pixels. Default 5.
	width: NumberLike?,
	-- Pixels the glow reaches. Default 12.
	glow: NumberLike?,
	-- A stroke that ends this close to its start, in pixels, is a loop. Default 40.
	closed: number?,
	-- Called with every finished stroke that `on_loop` does not take.
	on_stroke: ((stroke: Item) -> ...any)?,
	-- Called with a stroke that closes, and the area inside it.
	on_loop: ((stroke: Item, region: Region) -> ...any)?,
}

export type SpinnerOptions = {
	at: PointLike?,
	-- Default `{ 0, 0 }`.
	offset: Pair?,
	-- Pixels across. Default 48.
	size: Size?,
	-- Line width in pixels. Default 5.
	width: NumberLike?,
	-- Default "#5cc7ff".
	color: Color?,
	-- Default 1.
	z: NumberLike?,
	-- Default none.
	tags: { string }?,
}

export type RingOptions = {
	at: PointLike?,
	-- Default `{ 0, 0 }`.
	offset: Pair?,
	-- How full it is, 0 to 1. Default 0.
	value: NumberLike?,
	-- Pixels across. Default 64.
	size: Size?,
	-- Line width in pixels. Default 6.
	width: NumberLike?,
	-- Default "#5cc7ff".
	color: Color?,
	-- Default 1.
	z: NumberLike?,
	-- Default none.
	tags: { string }?,
}

export type WaveformOptions = {
	at: PointLike?,
	-- Default `{ 0, 0 }`.
	offset: Pair?,
	-- 0 to 1, such as `rec.level`. Default 0.
	level: NumberLike?,
	-- How many bars. Default 11.
	bars: number?,
	-- `{ width, height }` in pixels. Default `{ 130, 64 }`.
	size: { number }?,
	-- Default "#5cc7ff".
	color: Color?,
	-- Default 1.
	z: NumberLike?,
	-- Default none.
	tags: { string }?,
}

export type NoteOptions = {
	at: PointLike?,
	-- Default `{ 0, 0 }`.
	offset: Pair?,
	-- Default empty.
	text: (string | number)?,
	-- Font size in pixels. Default 24.
	size: NumberLike?,
	-- The text's colour. Default a near black.
	color: Color?,
	-- The paper's colour. Default a pale yellow.
	background: Color?,
	-- Wraps at this width in pixels. Default 360.
	max_width: number?,
	-- Default 0.
	z: NumberLike?,
	-- Default `{ "grabbable" }`.
	tags: { string }?,
}

export type VoiceOptions = {
	-- A gesture that ends the recording, or a list of them. Default none.
	stop: (Trigger | { Trigger })?,
	-- Longest recording in seconds. Default 15.
	max: number?,
	-- Where to show that it listens and thinks. Default: nowhere.
	at: PointLike?,
	-- The provider that writes it down. Default "stt".
	provider: string?,
	-- Default: the provider finds out.
	language: string?,
}

export type ScaleKind = "major" | "minor" | "major_pentatonic" | "minor_pentatonic" | "chromatic"

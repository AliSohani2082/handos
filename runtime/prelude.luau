-- Builds the `handos` table of one package.
--
-- `raw` holds the host functions (crates/handos-script/src/api). Each returns `true, …` or
-- `false, code, message`; here they become functions that raise errors, methods and handles.
-- An async one is followed by a yield: the scheduler resumes the coroutine with the same kind of
-- result. Scripts never see `raw`, and everything handed out here is frozen.

local raw = ...

local info, yield, freeze, setmeta = debug.info, coroutine.yield, table.freeze, setmetatable
local sub = string.sub

---- Errors ----

local Failure = freeze({
	__tostring = function(e)
		local text = `{e.code}: {e.message}`
		return if e.where == "" then text else `{e.where}: {text}`
	end,
	__metatable = "locked",
})

-- The line of the script that made the failing call. An error keeps its place because a coroutine
-- that has waited once has no stack left when its error is reported.
local function place()
	local inside = ""
	for level = 3, 30 do
		local source, line = info(level, "sl")
		if not source then
			break
		end
		if source ~= "handos" and source ~= "[C]" then
			if sub(source, 1, 4) ~= "std/" then
				return `{source}:{line}`
			end
			-- The standard library passes on what it was given; name its caller if there is one.
			if inside == "" then
				inside = `{source}:{line}`
			end
		end
	end
	return inside
end

local function fail(code, message)
	error(setmeta({ code = code, message = message, where = place() }, Failure), 0)
end

local function check(ok, ...)
	if ok then
		return ...
	end
	fail(...)
end

local function await(ok, ...)
	if ok then
		return check(yield())
	end
	fail(...)
end

local function sync(f)
	return function(...)
		return check(f(...))
	end
end

local function async(f)
	return function(...)
		return await(f(...))
	end
end

-- A table of the API: read-only, and a name it does not have is an error instead of `nil`.
local function module(name, fields, meta)
	meta = meta or {}
	meta.__tostring = function()
		return name
	end
	meta.__index = meta.__index
		or function(_, key)
			fail("invalid_argument", `{name} has no "{tostring(key)}"`)
		end
	-- In this order: a frozen table takes no metatable, and one with a locked metatable cannot be
	-- frozen.
	freeze(setmeta(fields, meta))
	meta.__metatable = "locked"
	freeze(meta)
	return fields
end

-- The metatable of something scripts hold. Its methods are looked up by name.
local function class(name, methods, show)
	return freeze({
		__index = freeze(methods),
		__metatable = "locked",
		__tostring = show or function()
			return name
		end,
	})
end

local function frozen(value)
	if type(value) == "table" then
		for _, inner in value do
			frozen(inner)
		end
		freeze(value)
	end
	return value
end

local function options(call, opts, known)
	if opts == nil then
		return {}
	end
	if type(opts) ~= "table" then
		fail("invalid_argument", `{call} takes a table of options, got a {type(opts)}`)
	end
	for name in opts do
		if type(name) == "string" and not known[name] then
			fail("invalid_argument", `{call} has no option "{name}"`)
		end
	end
	return opts
end

---- Handles ----

local function drop(self)
	check(raw.drop(self))
end

local Handle = class("handle", { remove = drop, cancel = drop })
local Pushed = class("pushed mode", { pop = drop, remove = drop, cancel = drop })

local function handle(f)
	return function(...)
		return setmeta({ id = check(f(...)) }, Handle)
	end
end

---- Values that change by themselves ----

local get = sync(raw.get)
local watch = handle(raw.watch)
local offset, smooth = sync(raw.offset), sync(raw.smooth)

check(raw.methods("Point", { get = get, watch = watch, offset = offset, smooth = smooth }))
check(raw.methods("Boolean", { get = get, watch = watch }))
check(raw.methods("Number", {
	get = get,
	watch = watch,
	scale = sync(raw.scale),
	clamp = sync(raw.clamp),
	remap = sync(raw.remap),
}))
check(raw.methods("Region", {}))
check(raw.methods("Image", {}))
check(raw.methods("Audio", {}))

-- A position as it was at one moment: numbers in `x` and `y` that also work as a fixed Point.
local Position = class("position", {
	get = function(self)
		return self
	end,
	offset = offset,
	smooth = smooth,
}, function(self)
	return string.format("(%.0f, %.0f)", self.x, self.y)
end)

local lerp = sync(raw.lerp)
local signal = module("h.signal", {
	lerp = lerp,
	mid = function(a, b)
		return lerp(a, b, 0.5)
	end,
	distance = sync(raw.distance),
	angle = sync(raw.angle),
	constant = sync(raw.constant),
	spring = sync(raw.spring),
	timer = sync(raw.timer),
})

local point = module("h.point", { output = sync(raw.output_point) }, {
	__call = function(_, ...)
		return check(raw.point(...))
	end,
})

---- Hands ----

local FINGERS = { "thumb", "index", "middle", "ring", "pinky" }
local JOINTS = { "mcp", "pip", "dip", "tip" }
local THUMB_JOINTS = { "cmc", "mcp", "ip", "tip" }

local function hand_table(side)
	local function finger(kind, number)
		local name = FINGERS[number]
		local fields = { name = name }
		for joint, label in if number == 1 then THUMB_JOINTS else JOINTS do
			fields[label] = check(raw.hand_point(side, kind, (number - 1) * 4 + joint))
		end
		if kind == "joint" then
			fields.extension = check(raw.hand_number(side, "extension", name))
		end
		return module(`{side} {name} finger`, fields)
	end

	local function fingers(kind, fields)
		fields.wrist = check(raw.hand_point(side, kind, 0))
		fields.fingers = {}
		for number, name in FINGERS do
			fields[name] = finger(kind, number)
			fields.fingers[number] = fields[name]
		end
		freeze(fields.fingers)
		return fields
	end

	local pinches = {}
	local hand = fingers("joint", {
		side = side,
		palm = module(`{side} palm`, { center = check(raw.hand_point(side, "palm")) }),
		aim = check(raw.hand_point(side, "aim")),
		facing = check(raw.hand_number(side, "facing")),
		roll = check(raw.hand_number(side, "roll")),
		quality = check(raw.hand_number(side, "quality")),
		visible = check(raw.hand_visible(side)),
		align = module(`{side} hand, aligned`, fingers("align", {})),
		pinch = function(_, name)
			local pinch = pinches[name]
			if not pinch then
				pinch = freeze({
					strength = check(raw.hand_number(side, "pinch", name)),
					point = check(raw.hand_point(side, "pinch", name)),
				})
				pinches[name] = pinch
			end
			return pinch
		end,
		pose = function(_)
			return check(raw.hand_pose(side))
		end,
	})
	return module(`{side} hand`, hand)
end

local left, right = hand_table("left"), hand_table("right")
local hand = module("h.hand", {
	left = left,
	right = right,
	any = module("h.hand.any (it only stands for a hand in a trigger)", { side = "any" }),
	other = function(of)
		if of == left then
			return right
		elseif of == right then
			return left
		end
		fail("invalid_argument", "h.hand.other takes h.hand.left or h.hand.right")
	end,
})

---- Gestures, bindings and modes ----

check(raw.methods("Trigger", {
	hold = sync(raw.hold),
	tap = sync(raw.tap),
	double_tap = sync(raw.double_tap),
	cooldown = sync(raw.cooldown),
	priority = sync(raw.priority),
	claims = sync(raw.claims),
}))

local gesture = module("h.gesture", {
	pinch = sync(raw.pinch),
	near = sync(raw.near),
	pose = sync(raw.pose),
	facing = sync(raw.facing),
	extended = sync(raw.extended),
	motion = sync(raw.motion),
	cross = sync(raw.cross),
	inside = sync(raw.inside),
	present = sync(raw.present),
	custom = sync(raw.custom),
	learned = sync(raw.learned),
	all = sync(raw.all),
	any = sync(raw.any),
	none = sync(raw.none),
	seq = sync(raw.seq),
})

local mode = module("h.mode", {
	define = sync(raw.mode_define),
	set = sync(raw.mode_set),
	push = function(name)
		return setmeta({ id = check(raw.mode_push(name)) }, Pushed)
	end,
	current = sync(raw.mode_current),
	sleep = sync(raw.mode_sleep),
	wake = sync(raw.mode_wake),
})

---- Canvas ----

local function chain(f)
	return function(self, ...)
		check(f(self, ...))
		return self
	end
end

local Item = class("item", {
	set = chain(raw.set),
	animate = chain(raw.animate),
	remove = sync(raw.remove),
	position = sync(raw.item_point),
	bounds = sync(raw.bounds),
	exists = sync(raw.exists),
	content = sync(raw.content),
	finish = sync(raw.finish),
	closed = sync(raw.closed),
	region = sync(raw.region),
	pluck = sync(raw.pluck),
	persist = function()
		fail("unsupported", "item:persist is not part of this version of handOs; use h.store")
	end,
}, function(self)
	return `{self.kind} item {self.id}`
end)

local canvas = module("h.canvas", {
	text = sync(raw.text),
	image = sync(raw.image),
	shape = sync(raw.shape),
	stroke = sync(raw.stroke),
	string = sync(raw.string),
	group = sync(raw.group),
	skeleton = sync(raw.skeleton),
	find = sync(raw.find),
	each = handle(raw.each),
	burst = sync(raw.burst),
	feedback = sync(raw.feedback),
})

local interact = module("h.interact", {
	grab = handle(raw.grab),
	target = handle(raw.target),
	held = sync(raw.held),
})

---- The desktop ----

local desktop = module("h.desktop", {
	pointer = module("h.desktop.pointer", {
		position = check(raw.pointer_point()),
		follow = handle(raw.pointer_follow),
		move = sync(raw.pointer_move),
		move_by = sync(raw.pointer_move_by),
		down = sync(raw.pointer_down),
		up = sync(raw.pointer_up),
	}),
	click = sync(raw.click),
	scroll = sync(raw.scroll),
	key = sync(raw.key),
	key_down = sync(raw.key_down),
	key_up = sync(raw.key_up),
	type = async(raw.type),
	insert_text = async(raw.insert_text),
	insert_image = async(raw.insert_image),
	clipboard = module("h.desktop.clipboard", {
		get = async(raw.clipboard_get),
		set = async(raw.clipboard_set),
	}),
	window_at = async(raw.window_at),
	active_window = async(raw.active_window),
	windows = async(raw.windows),
	focus = async(raw.focus),
	screenshot = async(raw.screenshot),
	exec = async(raw.exec),
	outputs = sync(raw.outputs),
})

---- Flows ----

check(raw.methods("Awaitable", {
	join = function(self)
		check(raw.join(self))
		local _, value = yield()
		return value
	end,
}))

local WAIT = freeze({ timeout = true, phase = true })

local Process = class("process", {
	wait = function(p, x, opts)
		opts = options("p:wait", opts, WAIT)
		check(raw.wait(p, { x }, opts.timeout, opts.phase))
		local index, value = yield()
		if index == 0 then
			return nil, "timeout"
		end
		return value
	end,
	wait_any = function(p, list)
		list = options("p:wait_any", list, WAIT)
		check(raw.wait_any(p, list, list.timeout, list.phase))
		local index, value = yield()
		if index == 0 then
			return nil, "timeout"
		end
		return index, value
	end,
	sleep = function(p, seconds)
		if type(seconds) ~= "number" then
			fail("invalid_argument", `p:sleep takes a number of seconds, got a {typeof(seconds)}`)
		end
		check(raw.sleep(p, { seconds }))
		yield()
	end,
	spawn = sync(raw.spawn),
	claim = sync(raw.claim),
	push_mode = function(p, name)
		return setmeta({ id = check(raw.process_mode(p, name)) }, Pushed)
	end,
	state = sync(raw.state),
	detach = sync(raw.detach),
	on_cleanup = sync(raw.on_cleanup),
	cancel = function(p)
		if check(raw.cancel(p)) then
			-- The process that called this ends here: nothing will ever resume it.
			yield()
		end
	end,
	alive = sync(raw.process_alive),
}, function(p)
	return `process {p.name} {p.process}`
end)

local Flow = class("flow", { start = sync(raw.flow_start), remove = drop, cancel = drop })

local function flow(name, opts, fn)
	if fn == nil and type(opts) == "function" then
		opts, fn = nil, opts
	end
	return setmeta({ id = check(raw.flow(name, opts, fn)), name = name }, Flow)
end

---- Sound, providers, network, storage ----

local Recording = class("recording", {
	stop = sync(raw.recording_stop),
	cancel = sync(raw.recording_cancel),
})

local audio = module("h.audio", {
	record = function(opts)
		local id, level, elapsed, done = check(raw.record(opts))
		return setmeta({ id = id, level = level, elapsed = elapsed, done = done }, Recording)
	end,
	play = sync(raw.play),
})

local Provider = class("provider", {
	call = function(self, ...)
		return await(raw.provider_call(self.name, ...))
	end,
	stream = function()
		fail("unsupported", "provider:stream is not part of this version of handOs; use :call")
	end,
})

local function provider(name)
	if type(name) ~= "string" then
		fail("invalid_argument", `h.provider takes the name of a provider, got a {typeof(name)}`)
	end
	return setmeta({ name = name }, Provider)
end

local store = module("h.store", {
	get = sync(raw.store_get),
	set = sync(raw.store_set),
	delete = function(key)
		check(raw.store_set(key, nil))
	end,
})

---- Logging ----

local function log(level)
	return function(...)
		local words = { ... }
		for i = 1, select("#", ...) do
			local value = words[i]
			local text = tostring(value)
			-- A plain table shows what is in it instead of its address.
			if type(value) == "table" and sub(text, 1, 7) == "table: " then
				text = check(raw.show(value))
			end
			words[i] = text
		end
		check(raw.log(level, table.concat(words, " ")))
	end
end

local print = log("info")

---- Modules ----

local LOADING = {}
local modules = {}

local function require(name)
	local found = modules[name]
	if found == LOADING then
		fail("invalid_argument", `module "{name}" is not ready: it requires itself, or failed`)
	elseif found then
		return found.value
	end
	local chunk = check(raw.module(name))
	if not chunk then
		fail("invalid_argument", `there is no module "{name}": no file modules/{name}.luau`)
	end
	modules[name] = LOADING
	local value = chunk()
	modules[name] = { value = value }
	return value
end

-- `h.std.pointer` and the others are files of their own, loaded when they are first used; what
-- `std/init.luau` returns is found in `h.std` itself.
local parts = {}

local function part(name)
	if parts[name] == nil then
		local chunk = check(raw.std(name))
		parts[name] = if chunk then freeze(chunk()) else false
	end
	return parts[name]
end

local std = module("h.std", {}, {
	__index = function(_, name)
		if type(name) == "string" and name ~= "init" then
			local found = part(name) or part("init")[name]
			if found then
				return found
			end
		end
		fail("invalid_argument", `h.std has no "{tostring(name)}"`)
	end,
})

---- All of it ----

check(raw.parts(left, right, Item, Process, Position))

local handos = module("handos", {
	hand = hand,
	gesture = gesture,
	on = handle(raw.on),
	mode = mode,
	canvas = canvas,
	point = point,
	signal = signal,
	interact = interact,
	desktop = desktop,
	flow = flow,
	audio = audio,
	provider = provider,
	http = module("h.http", { request = async(raw.http) }),
	json = module("h.json", {
		encode = sync(raw.json_encode),
		decode = sync(raw.json_decode),
		null = raw.null,
	}),
	after = handle(raw.after),
	every = handle(raw.every),
	on_ready = sync(raw.on_ready),
	time = sync(raw.time),
	store = store,
	secret = sync(raw.secret),
	log = module("h.log", {
		debug = log("debug"),
		info = print,
		warn = log("warn"),
		error = log("error"),
	}),
	notify = sync(raw.notify),
	std = std,
	backend = module("h.backend", { supports = sync(raw.supports) }),
	config = frozen(check(raw.config())),
	can = sync(raw.can),
	version = raw.version,
	api = raw.api,
})

return handos, require, print

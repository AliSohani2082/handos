--!strict
-- Strings in the air. Pinch with both hands and pull them apart: a string hangs between them. Flick it
-- with an index finger and it sounds; the longer it is, the deeper. Pinch an end to move it. Bring both
-- ends together and the string is gone; two fists clear them all.
--
--   handos preview examples/air_strings.luau

local h, g, music = handos, handos.gesture, handos.std.music

-- The hands are musicians here: they neither move the pointer nor fall asleep while they play.
h.std.setup({ pointer = false, clutch = { sleep = false, auto_sleep = 60 }, items = false })
h.canvas.feedback({ hands = false, pinch_dot = false })
for _, hand in { h.hand.left, h.hand.right } do
	h.canvas.skeleton(hand):set({
		color = "#ff3b4f",
		joints = { color = "#4dff88", radius = 4.5 },
		width = 2.5,
		glow = 6,
	})
end

---- Notes ----

-- Whatever is played together in this scale sounds well.
local NOTES = music.scale("C", "minor_pentatonic", "C3", "C6")
local SHORT, LONG = 0.06, 0.57 -- of the screen's width, for the highest and the deepest note
local COLOURS = { "#5ce1ff", "#ff6ad5", "#ffd166", "#7dff9b", "#b79cff", "#ff9f5c" }
local MOST = 8 -- strings at a time

local screen = h.signal.distance(h.point.output(0, 0), h.point.output(1, 0))

local function note_for(length: number): number
	local depth = math.clamp((length - SHORT) / (LONG - SHORT), 0, 1)
	return NOTES[#NOTES - math.round(depth * (#NOTES - 1))]
end

---- The panel in the lower right corner ----

local WIDTH, HEIGHT, ROWS = 300, 190, 5
local panel = h.point.output(1, 1):offset(-WIDTH / 2 - 32, -HEIGHT / 2 - 32)
h.canvas.shape({
	kind = "rect",
	at = panel,
	size = { WIDTH, HEIGHT },
	radius = 14,
	fill = "#0b1120d9",
	stroke = "#ffffff2e",
	z = 20,
})

local function row(y: number, align: "left" | "right", color: string, opacity: number): Item
	return h.canvas.text({
		text = "",
		size = 15,
		width = WIDTH - 40,
		align = align,
		color = color,
		opacity = opacity,
		at = panel:offset(0, y),
		z = 21,
	})
end

row(-HEIGHT / 2 + 26, "left", "#ffffff", 1):set({ text = "Live Tracking" })
-- One light per hand, lit while the camera sees it.
for i, hand in { h.hand.left, h.hand.right } do
	local at = panel:offset(WIDTH / 2 - 54 + i * 16, -HEIGHT / 2 + 26)
	h.canvas.shape({ kind = "ellipse", at = at, size = 9, fill = "#ffffff30", z = 21 })
	h.canvas.shape({
		kind = "ellipse",
		at = at,
		size = 9,
		fill = "#4dff88",
		glow = 6,
		z = 22,
		visible = hand.visible,
	})
end

local rows: { { what: Item, note: Item } } = {}
local lines: { { what: string, note: string } } = {}
for i = 1, ROWS do
	local y = -HEIGHT / 2 + 34 + i * 27
	local opacity = 0.3 + 0.7 * i / ROWS
	rows[i] = { what = row(y, "left", "#c7d2e5", opacity), note = row(y, "right", "#ffffff", opacity) }
end

local function report(what: string, note: string?)
	h.log.info(if note then `{what} {note}` else what)
	table.insert(lines, { what = what, note = note or "" })
	if #lines > ROWS then
		table.remove(lines, 1)
	end
	for i, line in lines do
		local at = rows[ROWS - #lines + i]
		at.what:set({ text = line.what })
		at.note:set({ text = line.note })
	end
end

---- Strings ----

-- `length` is a part of the screen's width; until `quiet` the string ignores fingers.
type Cord = { process: Process, line: Item, length: () -> number, colour: string, quiet: number }

local cords: { Cord } = {}
local made = 0

-- The string swings and sounds, sparks fly and its note rises from where it was struck.
local function sound(cord: Cord, along: number, strength: number, at: PointLike)
	local note = note_for(cord.length())
	cord.line:pluck(along, strength)
	h.audio.play({
		note = note,
		gain = 0.3 + 0.5 * strength,
		bright = 0.3 + 0.6 * strength,
		pan = (along - 0.5) * 0.8,
		decay = 3,
	})
	h.canvas.burst({
		at = at,
		color = cord.colour,
		count = math.round(14 + 26 * strength),
		speed = 180 + 260 * strength,
		life = 0.9,
		size = 3.5,
	})
	local label = h.canvas.text({
		text = music.name(note),
		size = 34,
		color = cord.colour,
		at = at,
		offset = { 0, -34 },
		z = 15,
	})
	label:animate({ offset = { 0, -120 }, opacity = 0 }, 1.3, "out")
	h.after(1.3, function()
		label:remove()
	end)
	return music.name(note)
end

local hint = h.canvas.text({
	text = "Pinch with both hands and pull them apart",
	size = 26,
	color = "#ffffffb0",
	at = h.point.output(0.5, 0.8),
})

local L, R = h.hand.left, h.hand.right
local both = g.all({ g.pinch({ hand = L }), g.pinch({ hand = R }) })
local neither = g.none({ g.pinch({ hand = L }), g.pinch({ hand = R }) }):hold(0.15)

-- An end follows the fingers that pinch it and stays where they open, or where the camera loses them.
-- If they close again before the other hand has let go as well, they still hold it: the camera is
-- mistaken now and then.
local function follow(p: Process, hand: Hand, handle: Item)
	local pinch = g.pinch({ hand = hand })
	repeat
		handle:set({ at = hand:pinch("index").point })
		p:wait(g.none({ pinch }))
		local at = handle:position():get()
		if at then
			handle:set({ at = at })
		end
	until p:wait_any({ pinch, neither }) == 2
end

local pulled: Process? -- it makes the string that is being pulled

-- Every string is a process of its own. Whatever a process has made goes away with it.
h.flow("string", { trigger = both, concurrency = "parallel", on_sleep = "keep" }, function(p)
	if pulled and pulled:alive() then
		return
	end
	pulled = p
	made += 1
	local colour = COLOURS[(made - 1) % #COLOURS + 1]
	local function handle(hand: Hand): Item
		return h.canvas.shape({
			kind = "ellipse",
			at = hand:pinch("index").point,
			on_anchor_lost = "hold",
			size = 15,
			fill = "#0b1120",
			stroke = colour,
			stroke_width = 3,
			glow = 8,
			z = 11,
		})
	end
	local left, right = handle(L), handle(R)
	local pixels = h.signal.distance(left, right)
	local cord: Cord = {
		process = p,
		line = h.canvas.string({ from = left, to = right, color = colour, width = 3.5, glow = 20 }),
		length = function()
			return (pixels:get() or 0) / (screen:get() or 1920)
		end,
		colour = colour,
		quiet = 0,
	}
	local middle = h.signal.mid(left, right)

	p:state("stretching")
	report("both hands pinch")
	if hint:exists() then
		hint:remove(0.6)
	end
	local tag = h.canvas.text({ text = "", size = 24, color = colour, at = middle, offset = { 0, -32 } })
	local reading = pixels:watch(15, function()
		tag:set({ text = music.name(note_for(cord.length())) })
	end)
	local ends = {
		p:spawn(function()
			follow(p, L, left)
		end),
		p:spawn(function()
			follow(p, R, right)
		end),
	}
	for _, one in ends do
		one:join()
	end
	pulled = nil
	reading:remove()
	tag:remove(0.5)

	-- Too short to be meant.
	local function is_gone(): boolean
		return cord.length() < SHORT * 0.7
	end
	if is_gone() then
		return
	end

	p:state("hanging")
	table.insert(cords, cord)
	p:on_cleanup(function()
		local place = table.find(cords, cord)
		if place then
			table.remove(cords, place)
		end
	end)
	if #cords > MOST then
		cords[1].process:cancel()
	end
	report("new string", sound(cord, 0.5, 0.6, middle))
	cord.quiet = h.time() + 0.25 -- the hands that made it are still on their way

	for _, one in { left, right } do
		h.interact.grab(one, {
			hover_radius = 0.9,
			grab_radius = 0.6,
			on_grab = function()
				cord.quiet = math.huge
			end,
			on_drop = function()
				if is_gone() then
					report("string gone")
					h.canvas.burst({ at = middle, color = colour, count = 40, speed = 320 })
					p:cancel()
				else
					cord.quiet = h.time() + 0.3
					report("tuned", sound(cord, 0.5, 0.4, middle))
				end
			end,
			on_cancel = function()
				cord.quiet = h.time() + 0.3
			end,
		})
	end
	h.on(g.cross({ line = cord.line, fingers = { "index", "middle" } }), function(e)
		local hand, along, speed = e.hand, e.along, e.speed
		if not (hand and along and speed) or h.time() < cord.quiet then
			return
		end
		-- A bent finger only comes along, and a pinching one holds something else.
		local finger = if e.finger == "middle" then hand.middle else hand.index
		if (finger.extension:get() or 0) < 0.3 or (hand:pinch("index").strength:get() or 0) > 0.6 then
			return
		end
		cord.quiet = h.time() + 0.08 -- the next finger belongs to the same stroke
		local side = if hand == L then "left" else "right"
		local note = sound(cord, along, math.clamp(speed / 14, 0.25, 1), e.point)
		report(`{side} {e.finger} flick`, note)
	end)
	p:sleep(math.huge)
end)

h.on(g.all({ g.pose({ hand = L, is = "fist" }), g.pose({ hand = R, is = "fist" }) }):hold(0.8), function()
	report("both hands fist", `{#cords} strings gone`)
	for _, cord in table.clone(cords) do
		cord.process:cancel()
	end
end)

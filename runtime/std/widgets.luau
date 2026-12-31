--!nonstrict
-- Small things made of canvas items. Each returns one item: move it, fade it or remove it as a whole.

local h = handos

local ACCENT = "#5cc7ff"
local TRACK = "#ffffff30"

-- Everything the widgets have in common goes to the group.
local function group(o, children)
	return h.canvas.group({
		at = o.at or nil,
		offset = o.offset,
		z = o.z,
		tags = o.tags,
		children = children,
	})
end

local function circle(o, more)
	local shape = {
		kind = "ellipse",
		offset = { 0, 0 },
		size = o.size,
		stroke_width = o.width,
		stroke = TRACK,
	}
	for name, value in more or {} do
		shape[name] = value
	end
	return h.canvas.shape(shape)
end

-- Turns for as long as something takes.
local function spinner(opts)
	local o = h.std.options("h.std.spinner", opts, {
		at = false,
		offset = { 0, 0 },
		size = 48,
		width = 5,
		color = ACCENT,
		z = 1,
		tags = {},
	})
	-- One turn a second. After an hour it stands still, and whatever it waits for is not coming.
	local turn = h.signal.timer(3600):scale(3600 * 2 * math.pi)
	return group(o, {
		circle(o),
		circle(o, { stroke = o.color, sweep = 0.3, rotation = turn, glow = 10 }),
	})
end

-- How far something has come: `value` is a number from 0 to 1, or a signal.
local function ring(opts)
	local o = h.std.options("h.std.ring", opts, {
		at = false,
		offset = { 0, 0 },
		value = 0,
		size = 64,
		width = 6,
		color = ACCENT,
		z = 1,
		tags = {},
	})
	return group(o, {
		circle(o),
		circle(o, { stroke = o.color, sweep = o.value, glow = 10 }),
	})
end

-- Bars that dance with a level from 0 to 1, such as `rec.level`.
local function waveform(opts)
	local o = h.std.options("h.std.waveform", opts, {
		at = false,
		offset = { 0, 0 },
		level = 0,
		bars = 11,
		size = { 130, 64 },
		color = ACCENT,
		z = 1,
		tags = {},
	})
	local level = if type(o.level) == "number" then h.signal.constant(o.level) else o.level
	local step = o.size[1] / o.bars
	local middle = (o.bars + 1) / 2
	local bars = {}
	for i = 1, o.bars do
		-- The middle ones are the tallest and the quickest, so that a syllable runs outwards.
		local out = math.abs(i - middle) / middle
		local tall = o.size[2] * (1 - 0.85 * out * out)
		local height = h.signal
			.spring(level, { stiffness = 700 - 500 * out, damping = 30 - 8 * out })
			:remap(0, 1, step / 2, tall)
			:clamp(step / 2, o.size[2])
		bars[i] = h.canvas.shape({
			kind = "rect",
			offset = { (i - middle) * step, 0 },
			size = { step / 2, height },
			radius = step / 4,
			fill = o.color,
		})
	end
	return group(o, bars)
end

-- A slip of paper that can be picked up (`h.std.items`).
local function note(opts)
	local o = h.std.options("h.std.note", opts, {
		at = false,
		offset = { 0, 0 },
		text = false,
		size = 24,
		color = "#26221a",
		background = "#ffe58a",
		max_width = 360,
		z = 0,
		tags = { "grabbable" },
	})
	return h.canvas.text({
		text = o.text or "",
		at = o.at or nil,
		offset = o.offset,
		size = o.size,
		color = o.color,
		background = o.background,
		padding = 14,
		radius = 10,
		max_width = o.max_width,
		z = o.z,
		tags = o.tags,
	})
end

return { spinner = spinner, ring = ring, waveform = waveform, note = note }

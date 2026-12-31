--!nonstrict
-- What hands do when nobody says otherwise. The standard library uses only the public API: to change
-- a part of it, copy its file (`handos api --std pointer`) into `modules/` and require that instead.

local h = handos

-- Fills in the options that were not given and refuses names that do not exist. A default of `false`
-- stands for "none".
local function options(call, given, defaults)
	if given == nil or given == true then
		given = {}
	elseif type(given) ~= "table" then
		local message = `{call} takes a table of options, got a {type(given)}`
		error({ code = "invalid_argument", message = message })
	end
	for name in given do
		if defaults[name] == nil then
			error({ code = "invalid_argument", message = `{call} has no option "{name}"` })
		end
	end
	local all = table.clone(defaults)
	for name, value in given do
		all[name] = value
	end
	return all
end

local PARTS = { "pointer", "clutch", "items", "draw" }

-- Each part is `true`, `false` or a table with its options.
local function setup(opts)
	local on = options("h.std.setup", opts, {
		pointer = true,
		clutch = true,
		items = true,
		draw = false,
	})
	for _, name in PARTS do
		if on[name] then
			h.std[name].setup(on[name])
		end
	end
end

local widgets = h.std.widgets

return {
	setup = setup,
	options = options,
	spinner = widgets.spinner,
	ring = widgets.ring,
	waveform = widgets.waveform,
	note = widgets.note,
}

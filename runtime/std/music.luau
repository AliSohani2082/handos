--!nonstrict
-- Notes by name, number and scale. Numbers are those of MIDI: 60 is C4, 69 is A4 with 440 Hz.

local NAMES = { "C", "D♭", "D", "E♭", "E", "F", "G♭", "G", "A♭", "A", "B♭", "B" }
local STEPS = { C = 0, D = 2, E = 4, F = 5, G = 7, A = 9, B = 11 }
local ACCIDENTALS = { [""] = 0, ["#"] = 1, ["♯"] = 1, b = -1, ["♭"] = -1 }

local SCALES = {
	major = { 0, 2, 4, 5, 7, 9, 11 },
	minor = { 0, 2, 3, 5, 7, 8, 10 },
	major_pentatonic = { 0, 2, 4, 7, 9 },
	minor_pentatonic = { 0, 3, 5, 7, 10 },
	chromatic = { 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11 },
}

-- 75 is "E♭5".
local function name(number)
	number = math.round(number)
	return NAMES[number % 12 + 1] .. tostring(number // 12 - 1)
end

-- "E♭5" is 75.
local function number(note)
	if type(note) == "number" then
		return note
	end
	local letter, accidental, octave = string.match(note, "^(%a)([^%d%-]*)(%-?%d+)$")
	local step = letter and STEPS[string.upper(letter)]
	local shift = accidental and ACCIDENTALS[accidental]
	if not (step and shift) then
		local message = `"{note}" is not a note such as "C4" or "E♭5"`
		error({ code = "invalid_argument", message = message })
	end
	return ((tonumber(octave) :: number) + 1) * 12 + step + shift
end

-- The notes of a scale between two notes: `scale("C", "minor_pentatonic", "C3", "C6")`.
local function scale(root, kind, low, high)
	local steps = SCALES[kind]
	if not steps then
		error({ code = "invalid_argument", message = `there is no scale "{kind}"` })
	end
	local first = number(root .. "0") % 12
	local inside = {}
	for _, step in steps do
		inside[(first + step) % 12] = true
	end
	local notes = {}
	for n = number(low), number(high) do
		if inside[n % 12] then
			table.insert(notes, n)
		end
	end
	return notes
end

return { name = name, number = number, scale = scale }

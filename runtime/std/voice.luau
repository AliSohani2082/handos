--!nonstrict
-- Listening to somebody, for flows: record until a gesture or a time limit, then have a provider write
-- it down. The first argument is the process of the flow.

local h = handos

local OPTIONS = {
	stop = false, -- a trigger that ends the recording, or a list of them
	max = 15, -- seconds
	at = false, -- where to show that it listens and thinks
	provider = "stt",
	language = false, -- let the provider find out
}

-- Records and returns the sound.
local function record(p, opts)
	local o = h.std.options("h.std.voice.record", opts, OPTIONS)
	local rec = h.audio.record({ max = o.max })
	local wave = o.at and h.std.waveform({ at = o.at, level = rec.level })
	local until_one = { rec.done }
	for _, trigger in if type(o.stop) == "table" then o.stop else { o.stop or nil } do
		table.insert(until_one, trigger)
	end
	p:wait_any(until_one)
	local audio = rec:stop()
	if wave then
		wave:remove({ fade = 0.15 })
	end
	return audio
end

-- What was said, as text.
local function transcribe(audio, opts)
	local o = h.std.options("h.std.voice.transcribe", opts, OPTIONS)
	local params = { audio = audio, language = o.language or nil }
	return h.provider(o.provider):call("transcribe", params).text
end

-- Both, with something to look at meanwhile.
local function dictate(p, opts)
	local o = h.std.options("h.std.voice.dictate", opts, OPTIONS)
	local audio = record(p, opts)
	local spinner = o.at and h.std.spinner({ at = o.at })
	local text = transcribe(audio, opts)
	if spinner then
		spinner:remove({ fade = 0.15 })
	end
	return text
end

return { record = record, transcribe = transcribe, dictate = dictate }

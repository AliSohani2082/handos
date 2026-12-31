--!strict
-- Speak a thought and get five words on your fingertips.
--
--   1. Hold your right palm to the camera and touch its middle with the left index finger, the back
--      of the left hand to the camera. A ring closes.
--   2. Take the finger away and speak. Close the right hand when you are done, and open it again.
--   3. Pinch a word with the left hand and pull until it comes off. It stays where you let go. Two
--      quick pinches type it into the window under it.
--   4. Shake the right hand to drop the words you did not take.
--
-- It needs two providers in handos.yaml: `stt` writes down what you say, `llm` picks the words. The
-- README says how to set them up. A preview can neither record nor call them, so apply it:
--
--   handos apply examples/five_words.luau        (`handos rollback` brings your own scripts back)

local h, g = handos, handos.gesture
local L, R = h.hand.left, h.hand.right

h.std.setup({ pointer = true, clutch = true, items = false })

-- Where the words sit, seen from their fingertips, thumb first: fanned out, so that all can be read.
local FAN = { { -84, 4 }, { -64, -58 }, { 0, -108 }, { 68, -58 }, { 92, 4 } }

local palm_touch = g.all({
	g.near({ a = L.index.tip, b = R.palm.center, within = 0.35 }),
	g.pose({ hand = R, is = "open" }),
	g.facing({ hand = R, side = "palm" }),
	g.facing({ hand = L, side = "back" }),
}):hold(0.25)

h.flow("five_words", { trigger = palm_touch }, function(p)
	p:claim("hand:right") -- closing it ends the recording and nothing else

	p:state("recording")
	local closed = g.pose({ hand = R, is = "fist" })
	local audio = h.std.voice.record(p, { stop = closed, at = R.palm.center })

	p:state("thinking")
	local spinner = h.std.spinner({ at = R.palm.center })
	local heard = h.std.voice.transcribe(audio)
	local reply = h.provider("llm"):call("complete", {
		system = "Reply with exactly five words that catch the thought, in its language, as a JSON array of strings.",
		prompt = heard,
		format = "json",
	})
	spinner:remove({ fade = 0.15 })
	local words: { string } = reply.json or {}
	assert(#words == 5, "the model did not reply with five words")

	p:state("placing")
	p:wait(g.pose({ hand = R, is = "open" }), { timeout = 30 })
	for i, finger in R.fingers do
		local word = h.std.note({ text = words[i], at = finger.tip, offset = FAN[i], tags = { "word" } })
		h.std.items.adopt(word, {
			by = g.pinch({ hand = L, finger = "index" }),
			on_detach = function(item)
				p:detach(item) -- a plucked word outlives the flow
			end,
		})
		p:sleep(0.06)
	end

	p:wait(g.motion({ hand = R, kind = "shake" }), { timeout = 60 })
end)

--!strict
-- Writes down every gesture it recognises. For `gestures.json`, and to see what handOs makes of your
-- own hands: `handos preview scenarios/gestures.luau`.

local h, g = handos, handos.gesture

h.std.setup({ pointer = false, clutch = { sleep = false }, items = false })

local seen = h.canvas.text({
	text = "Show me a gesture",
	size = 48,
	at = h.point.output(0.5, 0.12),
	color = "#ffffff",
})

local function saw(what: string)
	h.log.info(what)
	seen:set({ text = what, scale = 1.25 })
	seen:animate({ scale = 1 }, 0.3, "out")
end

local POSES: { PoseName } = { "fist", "point", "peace", "thumb_up" }
local FINGERS: { FingerName } = { "index", "middle", "ring" }

for _, hand in { h.hand.left, h.hand.right } do
	local side = if hand == h.hand.left then "left" else "right"
	for _, pose in POSES do
		h.on(g.pose({ hand = hand, is = pose }):hold(0.25), function()
			saw(`{side} {pose}`)
		end)
	end
	for _, finger in FINGERS do
		h.on(g.pinch({ hand = hand, finger = finger }):tap(0.4), function()
			saw(`{side} {finger} tap`)
		end)
	end
	h.on(g.motion({ hand = hand, kind = "swipe" }), function(e)
		saw(`{side} swipe {e.direction}`)
	end)
	h.on(g.motion({ hand = hand, kind = "shake" }), function()
		saw(`{side} shake`)
	end)
end
h.on(g.near({ a = h.hand.left.index.tip, b = h.hand.right.index.tip, within = 0.5 }):hold(0.2), function()
	saw("fingertips together")
end)

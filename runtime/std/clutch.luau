--!nonstrict
-- Waking and sleeping by hand: an open palm wakes, a fist sends to sleep, and so do empty hands after
-- a while.

local h, g = handos, handos.gesture

local function setup(opts)
	local config = h.config.clutch or {}
	local o = h.std.options("h.std.clutch.setup", opts, {
		wake = config.wake ~= "hotkey",
		sleep = true,
		auto_sleep = 30, -- seconds without hands, or false
	})
	if o.wake then
		local palm = g.all({
			g.pose({ hand = h.hand.any, is = "open" }),
			g.facing({ hand = h.hand.any, side = "palm" }),
		})
		h.on(palm:hold(0.5), h.mode.wake, { mode = "sleep" })
	end
	if o.sleep then
		h.on(g.pose({ hand = h.hand.any, is = "fist" }):hold(1), h.mode.sleep, { mode = "any" })
	end
	if o.auto_sleep then
		local nobody = g.none({ g.present({ hand = h.hand.any }) })
		h.on(nobody:hold(o.auto_sleep, { ring = false }), h.mode.sleep, { mode = "any" })
	end
end

return { setup = setup }

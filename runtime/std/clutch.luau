--!nonstrict
-- Waking and sleeping by hand: an open palm that keeps still wakes, a fist sends to sleep, and so do
-- empty hands after a while.

local h, g = handos, handos.gesture

-- How far from upright the fingers may point to wake it, in radians. A hand on somebody's head lies on
-- its side, and so does hair that is mistaken for a hand.
local LEAN = 1
-- How far the hand may stray while it is held up, in hand widths. Whoever waves shows an open palm, too.
local STILL = 0.3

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
		local function wake(e)
			local roll = e.hand.roll:get()
			if roll and math.abs(roll) < LEAN then
				h.mode.wake()
			end
		end
		h.on(palm:hold(0.5, { still = STILL }), { began = wake, changed = wake }, { mode = "sleep" })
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

--!nonstrict
-- The hand as a mouse. The pointer follows it; a quick pinch clicks and a held one drags; the middle
-- finger does the right click and, once the hand moves, scrolls.

local h = handos
local pointer = h.desktop.pointer

-- A pinch this long, or one that moves this far (in hand widths), is more than a quick click.
local HOLD = 0.35
local MOVE = 0.3
-- But it drags or scrolls only once the hand has come this far, in pixels. Until then it may still be
-- a slow click.
local SLOP = 24

local function setup(opts)
	local config = h.config.pointer or {}
	local o = h.std.options("h.std.pointer.setup", opts, {
		hand = config.hand or "right",
		scroll_gain = config.scroll_gain or 1,
		right_click = true,
		scroll = true,
		mode = "default",
	})
	local hand = if type(o.hand) == "string" then h.hand[o.hand] else o.hand
	local where = { mode = o.mode }

	-- `aim` lies between the fingertips and stays put while they close.
	local follow = pointer.follow(hand.aim, where)
	local function go_on()
		follow:remove()
		follow = pointer.follow(hand.aim, where)
	end

	-- By the time it is clear what a pinch is, the hand has moved on. It is meant for what was under
	-- the pointer when the fingers closed. `from` is where the hand was, maybe beyond the screen.
	local start, from
	local function pinch(finger)
		local trigger = h.gesture
			.pinch({ hand = hand, finger = finger })
			:claims(`pinch:{hand.side}:{finger}`, "pointer")
		h.on(trigger, function()
			start, from = pointer.position:get(), hand.aim:get()
		end, where)
		return trigger
	end
	-- Fingers brush against each other: no other pinch takes over from a drag or a scroll.
	local BUSY = 1

	local index = pinch("index")
	h.on(index:tap(HOLD), function()
		h.desktop.click("left", { at = start })
	end, where)

	local function moved()
		local aim = hand.aim:get()
		return aim and from and vector.magnitude(vector.create(aim.x - from.x, aim.y - from.y)) > SLOP
	end

	-- The button is down and the pointer waits for the hand to move.
	local still = false
	local function drag()
		if still and moved() then
			still = false
			go_on()
		end
	end
	local function release()
		pointer.up("left")
		go_on()
	end
	h.on(index:hold(HOLD, { or_move = MOVE, ring = false }):priority(BUSY), {
		began = function()
			if start and from then
				follow:remove()
				pointer.move(start)
				still = true
			end
			pointer.down("left")
			drag()
		end,
		changed = drag,
		ended = release,
		cancelled = release,
	}, where)

	if not (o.right_click or o.scroll) then
		return
	end
	local middle = pinch("middle")
	local function right_click()
		if o.right_click then
			h.desktop.click("right", { at = start })
		end
	end
	h.on(middle:tap(HOLD), right_click, where)

	-- Once the hand moves, the page follows it, from where the fingers closed.
	local last
	local function scroll()
		local aim = hand.aim:get()
		if aim and (last or (o.scroll and moved())) then
			h.desktop.scroll(0, (aim.y - (last or from.y)) * o.scroll_gain)
			last = aim.y
		end
	end
	local function stop()
		if last then
			h.desktop.scroll(0, 0) -- lets the page glide on
		end
		go_on()
	end
	h.on(middle:hold(HOLD, { or_move = MOVE, ring = false }):priority(BUSY), {
		began = function()
			follow:remove()
			last = nil
			scroll()
		end,
		changed = scroll,
		ended = function()
			if not last then
				right_click()
			end
			stop()
		end,
		cancelled = stop,
	}, where)
end

return { setup = setup }

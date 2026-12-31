--!nonstrict
-- What hands do with things on the canvas: pick up whatever is tagged `grabbable`, type it with a
-- double pinch, shake it away.

local h, g = handos, handos.gesture

-- A pinch this short that hardly moves (in pixels) is a tap; two taps this close together are one
-- double pinch.
local TAP = 0.4
local STILL = 40
local GAP = 0.4

-- Types a text, or pastes a picture, into whatever lies under the item.
local function insert(item)
	local content, at = item:content(), item:position():get()
	if content == nil or not at then
		return
	end
	if type(content) == "string" then
		h.desktop.insert_text(content, { at = at })
	else
		h.desktop.insert_image(content, { at = at })
	end
end

-- Makes one item grabbable. `opts` are those of `h.interact.grab`, and `insert = false` leaves out
-- the double pinch.
local function adopt(item, opts)
	opts = if opts then table.clone(opts) else {}
	local types = opts.insert ~= false
	opts.insert = nil
	if opts.detach == nil then
		opts.detach = true
	end

	local since, from = 0, nil
	local last_tap = -GAP
	local on_grab, on_drop = opts.on_grab, opts.on_drop
	function opts.on_grab(item, hand)
		since, from = h.time(), item:position():get()
		if on_grab then
			on_grab(item, hand)
		end
	end
	function opts.on_drop(item, at, target)
		local now = h.time()
		local still = from and vector.magnitude(vector.create(at.x - from.x, at.y - from.y)) < STILL
		if types and still and now - since < TAP then
			if since - last_tap < GAP then
				last_tap = -GAP
				insert(item)
			else
				last_tap = now
			end
		end
		if on_drop then
			on_drop(item, at, target)
		end
	end
	return h.interact.grab(item, opts)
end

local function setup(opts)
	local o = h.std.options("h.std.items.setup", opts, {
		tag = "grabbable",
		insert = true,
		discard = true,
	})
	h.canvas.each({ tag = o.tag }, function(item)
		adopt(item, { insert = o.insert })
	end)
	if o.discard then
		h.on(g.motion({ hand = h.hand.any, kind = "shake" }), function(e)
			local item = h.interact.held(e.hand)
			if item then
				item:remove({ fade = 0.3 })
			end
		end, { mode = "any" })
	end
end

return { setup = setup, adopt = adopt, insert = insert }

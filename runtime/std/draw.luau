--!nonstrict
-- Drawing in the air. A peace sign turns draw mode on and off, a pinch is the pen, and shaking a hand
-- wipes everything out.

local h, g = handos, handos.gesture

local function setup(opts)
	local o = h.std.options("h.std.draw.setup", opts, {
		hand = h.hand.any,
		color = "#5cc7ff",
		width = 5,
		glow = 12,
		closed = 40, -- a stroke that ends this close to its start (in pixels) is a loop
		on_stroke = false, -- function(stroke), for every other finished stroke
		on_loop = false, -- function(stroke, region)
	})
	h.mode.define("draw", { badge = "draw" })

	local drawing
	h.on(g.pose({ hand = o.hand, is = "peace" }):hold(0.5), function()
		if drawing then
			drawing:pop()
			drawing = nil
		else
			drawing = h.mode.push("draw")
		end
	end)

	local strokes = {} -- the one each hand is drawing
	local function lift(e)
		local stroke = strokes[e.hand.side]
		strokes[e.hand.side] = nil
		if not stroke then
			return
		end
		stroke:finish()
		if e.phase ~= "ended" then
			return -- the hand was lost: keep what there is and draw no conclusions
		end
		local region = stroke:closed(o.closed) and stroke:region()
		if region and o.on_loop then
			o.on_loop(stroke, region)
		elseif o.on_stroke then
			o.on_stroke(stroke)
		end
	end
	h.on(g.pinch({ hand = o.hand, finger = "index" }), {
		began = function(e)
			strokes[e.hand.side] = h.canvas.stroke({
				from = e.hand:pinch("index").point,
				color = o.color,
				width = o.width,
				glow = o.glow,
				tags = { "stroke" },
			})
		end,
		ended = lift,
		cancelled = lift,
	}, { mode = "draw" })

	h.on(g.motion({ hand = o.hand, kind = "shake" }), function()
		for _, stroke in h.canvas.find({ tag = "stroke" }) do
			stroke:remove({ fade = 0.3 })
		end
	end, { mode = "draw" })
end

return { setup = setup }

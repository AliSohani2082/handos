--!strict
-- Three notes and a bin, for `things.json`. Whoever performs it sees the figure and not the notes,
-- so a pinch somewhere near one is enough.

local h = handos

h.std.setup({ pointer = true, clutch = true, items = true })

for i, text in { "carry me", "throw me away", "bin me" } do
	local at = h.point.output(0.28 * i - 0.06, 0.3)
	local note = h.std.note({ text = text, size = 40, at = at, tags = {} })
	h.std.items.adopt(note, { grab_radius = 1.5, hover_radius = 1.5 })
end

local bin = h.canvas.shape({
	kind = "rect",
	at = h.point.output(0.78, 0.76),
	size = { 560, 380 },
	radius = 20,
	fill = "#ffffff14",
	stroke = "#ffffff60",
})
h.canvas.text({ text = "bin", size = 40, at = bin, color = "#ffffff90" })
h.interact.target(bin, {
	on_drop = function(item)
		h.log.info(`binned {item:content()}`)
		item:remove({ fade = 0.2 })
	end,
})

-- Writes down what becomes of everything that is picked up.
for _, hand in { h.hand.left, h.hand.right } do
	local held: Item?, text = nil, ""
	h.every(0.1, function()
		local now = h.interact.held(hand)
		if held and held ~= now then
			h.log.info(if held:exists() then `put down {text}` else `{text} is gone`)
		end
		held = now
		text = if now then tostring(now:content()) else ""
	end)
end

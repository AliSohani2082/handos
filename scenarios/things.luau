--!strict
-- Three notes and a bin, for `things.json`.

local h = handos

h.std.setup({ pointer = true, clutch = true, items = true })

for i, text in { "carry me", "throw me away", "bin me" } do
	h.std.note({ text = text, at = h.point.output(0.2 + 0.15 * i, 0.3) })
end

local bin = h.canvas.shape({
	kind = "rect",
	at = h.point.output(0.8, 0.75),
	size = { 220, 180 },
	radius = 20,
	fill = "#ffffff14",
	stroke = "#ffffff60",
})
h.canvas.text({ text = "bin", at = bin, color = "#ffffff90" })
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

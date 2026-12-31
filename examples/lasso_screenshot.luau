--!strict
-- Draw a loop around something on the screen and take it with you.
--
--   1. A peace sign starts drawing. Hold up another one to end it.
--   2. Pinch, draw a loop and let go where it began. What was inside becomes a picture, cut out along
--      the loop.
--   3. Pinch the picture to carry it, twice to paste it into the window under it, and shake the hand
--      that holds it to throw it away.
--
-- A preview cannot take pictures of the screen, so apply it:
--
--   handos apply examples/lasso_screenshot.luau        (`handos rollback` brings your own scripts back)

local h = handos

local function take(loop: Item, region: Region)
	local at = loop:position():get()
	loop:remove()
	local picture = h.desktop.screenshot({ region = region })
	h.log.info(`a picture of {picture.width} × {picture.height}`)
	local item = h.canvas.image({ image = picture, at = at, scale = 0.9, tags = { "grabbable" } })
	item:animate({ scale = 1 }, 0.25, "out")
end

h.std.setup({
	pointer = true,
	clutch = true,
	items = true,
	draw = { on_loop = take },
})

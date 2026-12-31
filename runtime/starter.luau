--!strict
-- Your handOs script. `handos check` looks for mistakes, `handos preview` tries it out without touching
-- the desktop, and `handos apply` makes it live.
--
-- Ideas and all functions: `handos api`. The defaults below are Luau files too, and yours to copy and
-- change: `handos api --std pointer`.

local h = handos

h.std.setup({
	pointer = { hand = "right" }, -- point, pinch to click, hold to drag, middle finger for the rest
	clutch = { auto_sleep = 30 }, -- open palm wakes, a fist sleeps, so do 30 seconds without hands
	items = true, -- pinch what lies on the canvas to pick it up
	draw = false, -- `true`: a peace sign starts drawing
})

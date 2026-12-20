from ye_shapes import box, cylinder, material

slate = material("Slate", (0.025, 0.06, 0.09), 0.24)
mint = material("Mint", (0.22, 0.83, 0.55), 0.12)
cylinder("Plinth", (0, 0, 0.1), 1.5, 0.2, slate, 0.05)
for index, height in enumerate((0.45, 0.95, 1.55)):
    box("Bar", (0.64 * (index - 1), 0, 0.2 + height / 2), (0.5, 0.6, height), mint, 0.08)

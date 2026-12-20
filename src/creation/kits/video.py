from ye_encode import encode

width, height = 1280, 720


def frames():
    for frame in range(60):
        t = frame / 59
        edge = int(width * (t * t * (3 - 2 * t)))
        row = bytes((122, 215, 172)) * edge + bytes((18, 33, 43)) * (width - edge)
        yield row * height


encode(frames(), (width, height), 30, "output.mp4", verify="frames.png")

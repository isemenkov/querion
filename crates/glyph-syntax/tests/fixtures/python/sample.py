# Shapes and their areas.
import math

LIMIT = 10


class Point:
    """A point."""

    def __init__(self, x: int, y: int) -> None:
        self.x = x
        self.y = y

    def move(self, dx, dy=1):
        if dx > LIMIT:
            return None
        self.x += dx
        return math.sqrt(dx * dy + 1.5)


def area(shape):
    f = lambda a: a * 2
    with open("log") as log:
        log.write(f"area {shape}")
    return f(shape)

from math import cos, pi, sin

from geometry import angles, ring, tube


def build():
    for j, a in enumerate(angles(10)):
        points = []
        for i in range(23):
            t = i / 22
            b = pi * (0.08 + 0.84 * t)
            r = sin(b) * (1 + 0.065 * cos(3 * a + 4 * t))
            angle = a + 0.85 * (t - 0.5) + 0.21 * sin(2 * b)
            points.append((r * cos(angle), r * sin(angle), 0.89 * cos(b)))
        tube(
            f"Rib_{j}",
            "CortexCeramic",
            points,
            lambda t: 0.012 + 0.038 * sin(pi * t) ** 2,
        )
    for i in (-1, 1):
        ring("Meridian", "SynapseAlloy", 1.1, 0, 0.019, 32).rotation_euler = (
            1.25,
            i * 0.64,
            0,
        )
        ring("Portal", "CoreEmission", 0.25, i * 0.862, 0.024, 20, 5)

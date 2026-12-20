from math import copysign, cos, exp, pi, sin

from geometry import angles, lathe, loft, tube


def rounded(t):
    return copysign(abs(t) ** 0.8, t)


def cortex(side, a, b):
    x = rounded(cos(a) * cos(b))
    y = rounded(sin(a) * cos(b))
    z = rounded(sin(b))
    u = 10 * y + 2.1 * sin(4 * z + side) + 1.3 * x
    v = 8 * z + 1.9 * sin(5 * x + 2 * y) + 0.8 * sin(6 * y + side)
    fold = (
        sin(u + 1.4 * sin(v))
        + 0.67 * cos(v - 0.6 * cos(u))
        + 0.25 * sin(13 * x + 5 * y)
    )
    relief = 1 - 0.115 * exp(-3 * fold * fold) + 0.021 * cos(2 * v + u)
    return (
        side * (0.037 + 0.61 * (1 + x) * relief * (1 - 0.09 * y)),
        1.24 * y * relief,
        0.82 * z * relief + 0.12 * y - 0.09 * y * y,
    )


def build():
    for side, suffix in [(-1, "L"), (1, "R")]:
        loft(
            "Cortex_" + suffix,
            "CortexCeramic",
            [
                [cortex(side, a, pi * (i / 45 - 0.5)) for a in angles(84)]
                for i in range(1, 45)
            ],
            smooth=True,
        )
        for j in range(4):
            points = []
            for i in range(22):
                t = i / 21
                a = -pi / 2 + -0.54 * sin(pi * t) + 0.31 * j
                b = -1.38 + t * (1.31 + 0.19 * j)
                x, y, z = cortex(side, a, b)
                points.append(
                    (
                        x * (0.22 + 0.8 * sin(min(t * 3, 1) * pi / 2)),
                        y * 1.029,
                        z * 1.015,
                    )
                )
            tube(
                f"Synapse_{suffix}_{j}",
                "CoreEmission" if j == 1 else "SynapseAlloy",
                points,
                lambda t: 0.009 + 0.022 * (1 - t) ** 0.6,
            )
    lathe(
        "Core",
        "CoreEmission",
        [
            (-0.93, 0.07),
            (-0.88, 0.31),
            (-0.58, 0.39),
            (-0.17, 0.34),
            (0.23, 0.24),
            (0.64, 0.12),
            (0.82, 0.035),
        ],
        24,
        smooth=True,
    )

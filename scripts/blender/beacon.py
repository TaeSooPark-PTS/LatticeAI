from math import cos, sin

from geometry import angles, lathe, tube


def build():
    lathe(
        "BeaconSpine",
        "SynapseAlloy",
        [
            (-1, 0.025),
            (-0.62, 0.14),
            (-0.56, 0.105),
            (-0.34, 0.105),
            (-0.29, 0.155),
            (0.24, 0.155),
            (0.33, 0.09),
            (0.66, 0.075),
            (0.95, 0.012),
        ],
        12,
    )
    lathe("Pulse", "CoreEmission", [(0.31, 0.11), (0.54, 0.11), (0.67, 0.073)], 12)
    for j, (name, r, mat) in enumerate(
        [
            ("RingOuter", 0.92, "SynapseAlloy"),
            ("RingMid", 0.66, "CortexCeramic"),
            ("RingCore", 0.39, "CoreEmission"),
        ]
    ):
        for a in angles(3):
            points = []
            for i in range(13):
                b = a + j * 0.48 + 1.92 * i / 12
                points.append(
                    (r * cos(b), r * sin(b), 0.17 * (j - 1) + 0.056 * sin(3 * b + j))
                )
            tube(name, mat, points, lambda t: 0.025 + 0.035 * t)

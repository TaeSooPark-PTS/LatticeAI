from math import cos, sin

from geometry import angles, loft, ring


def build():
    rows = []
    for z, r, dx, twist in [
        (-1.3, 0.09, -0.12, 0),
        (-0.68, 0.54, 0, 0.17),
        (0.49, 0.64, 0.04, 0.0),
        (1.23, 0.105, 0.24, 0.26),
    ]:
        rows.append(
            [
                (
                    dx + r * cos(a + twist),
                    0.82 * r * sin(a + twist),
                    z + r * 0.27 * sin(2 * a + twist),
                )
                for a in angles(8)
            ]
        )
    loft("PrismOuter", "MemoryMineral", rows, bevel=0.016, segments=2)
    for i in range(5):
        z = (i - 2) * 0.245
        r = 0.41 - 0.026 * (i - 2) ** 2
        obj = loft(
            "PrismInner",
            "CoreEmission" if i == 2 else "NodeCrystal",
            [
                [(r * cos(a), r * 0.8 * sin(a), h) for a in angles(6)]
                for h in (-0.03, 0.03)
            ],
            bevel=0.012,
        )
        obj.location.z = z
        obj.rotation_euler = (0.18, -0.24, i * 0.22)
    ring("PrismRing", "SynapseAlloy", 0.74, 0, 0.028, 40).rotation_euler = (
        0.32,
        -0.41,
        0,
    )

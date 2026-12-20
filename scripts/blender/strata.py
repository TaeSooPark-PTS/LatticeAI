from math import cos, sin

from geometry import angles, loft


def build():
    for i, mat in enumerate(
        [
            "StrataStone",
            "SynapseAlloy",
            "CortexCeramic",
            "CoreEmission",
            "StrataStone",
            "MemoryMineral",
        ]
    ):
        rows = []
        height = 0.032 if i in (1, 3) else 0.097
        for h in (-height, height):
            row = []
            for a in angles(22):
                r = (1 - 0.026 * i) * (
                    1 + 0.073 * sin(3 * a + i * 0.34) + 0.036 * cos(7 * a - i * 0.21)
                )
                row.append(
                    (r * cos(a), 0.77 * r * sin(a), h + 0.042 * sin(2 * a + 0.3 * i))
                )
            rows.append(row)
        obj = loft(f"Stratum_{i}", mat, rows, bevel=0.021)
        obj.location = (0.045 * sin(i), 0.04 * cos(i), 0.24 * (i - 2.5))
        obj.rotation_euler.z = 0.081 * i

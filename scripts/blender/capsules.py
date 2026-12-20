from math import cos, pi, sin

from geometry import angles, lathe, mesh, ring


def source():
    lathe(
        "Capsule",
        "CapsuleGlassTint",
        [
            (-1, 0.22),
            (-0.94, 0.36),
            (-0.78, 0.46),
            (0.78, 0.46),
            (0.94, 0.36),
            (1, 0.22),
        ],
        20,
        smooth=True,
    )
    ring("CitationBand", "SynapseAlloy", 0.47, 0, 0.054, 24)
    for side in (-1, 1):
        ring("Seal", "CoreEmission", 0.36, 0.94 * side, 0.021, 16, 4)
    outline = [(-0.26, -0.61), (0.26, -0.61), (0.26, 0.42), (0.07, 0.61), (-0.26, 0.61)]
    verts = [(x, y, z) for y in (-0.05, 0.05) for x, z in outline]
    mesh(
        "Document",
        "CortexCeramic",
        verts,
        [
            tuple(range(5)),
            tuple(range(5, 10)),
            *((i, (i + 1) % 5, (i + 1) % 5 + 5, i + 5) for i in range(5)),
        ],
        bevel=0.018,
    )


def node():
    verts = [(0, 0, 1), (0, 0, -1)]
    verts.extend(
        (0.81 * cos(a + pi / 6), 0.81 * sin(a + pi / 6), 0.085 * (-1) ** i)
        for i, a in enumerate(angles(6))
    )
    return mesh(
        "KnowledgeNode",
        "NodeCrystal",
        verts,
        [(k, i + 2, (i + 1) % 6 + 2) for i in range(6) for k in (0, 1)],
        bevel=0.087,
    )

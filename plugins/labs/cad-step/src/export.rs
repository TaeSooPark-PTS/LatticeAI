//! Writes a model as a STEP file that follows AP214.

use crate::part21::{number, text};
use crate::solid::{Body, Curve, Face, Flat, Frame, Model, Path, Point, Product, Shell, Surface};
use crate::spline::{SplineCurve, SplineSurface};

struct Export<'a> {
    model: &'a Model,
    out: String,
    last: u64,
    corners: Vec<u64>,
    edges: Vec<u64>,
    surfaces: Vec<u64>,
    /// Whether curves on a surface are written, which have two directions.
    flat: bool,
    /// The space in which those curves lie.
    space: u64,
}

fn links(ids: &[u64]) -> String {
    let all: Vec<String> = ids.iter().map(|id| format!("#{id}")).collect();
    format!("({})", all.join(","))
}

fn listed(values: impl Iterator<Item = String>) -> String {
    format!("({})", values.collect::<Vec<_>>().join(","))
}

fn truth(value: bool) -> &'static str {
    if value {
        ".T."
    } else {
        ".F."
    }
}

fn counts(values: &[usize]) -> String {
    listed(values.iter().map(usize::to_string))
}

fn numbers(values: &[f64]) -> String {
    listed(values.iter().map(|value| number(*value)))
}

impl Export<'_> {
    fn add(&mut self, record: &str) -> u64 {
        self.last += 1;
        self.out.push_str(&format!("#{}={record};\n", self.last));
        self.last
    }

    fn triple(&mut self, kind: &str, place: Point) -> u64 {
        let place = if self.flat { &place[..2] } else { &place };
        self.add(&format!("{kind}('',{})", numbers(place)))
    }

    fn point(&mut self, place: Point) -> u64 {
        self.triple("CARTESIAN_POINT", place)
    }

    fn way(&mut self, way: Option<Point>) -> String {
        way.map_or("$".to_owned(), |way| {
            format!("#{}", self.triple("DIRECTION", way))
        })
    }

    fn frame(&mut self, frame: &Frame) -> u64 {
        let at = self.point(frame.at);
        if self.flat {
            let aside = self.way(frame.aside);
            return self.add(&format!("AXIS2_PLACEMENT_2D('',#{at},{aside})"));
        }
        let (up, aside) = (self.way(frame.up), self.way(frame.aside));
        self.add(&format!("AXIS2_PLACEMENT_3D('',#{at},{up},{aside})"))
    }

    fn vector(&mut self, way: Point, pace: f64) -> u64 {
        let way = self.triple("DIRECTION", way);
        self.add(&format!("VECTOR('',#{way},{})", number(pace)))
    }

    fn curve(&mut self, curve: &Curve) -> u64 {
        let record = match curve {
            Curve::Line { at, way, pace } => {
                let (at, way) = (self.point(*at), self.vector(*way, *pace));
                format!("LINE('',#{at},#{way})")
            }
            Curve::Circle { frame, radius } => {
                format!("CIRCLE('',#{},{})", self.frame(frame), number(*radius))
            }
            Curve::Ellipse { frame, radii } => format!(
                "ELLIPSE('',#{},{},{})",
                self.frame(frame),
                number(radii[0]),
                number(radii[1])
            ),
            Curve::Spline(spline) => self.spline_curve(spline),
        };
        self.add(&record)
    }

    fn spline_curve(&mut self, spline: &SplineCurve) -> String {
        let poles: Vec<u64> = spline.poles.iter().map(|pole| self.point(*pole)).collect();
        let [form, closed, crossing] = &spline.words;
        let base = format!(
            "{},{},.{form}.,.{closed}.,.{crossing}.",
            spline.degree,
            links(&poles)
        );
        let knots = format!(
            "{},{},.{}.",
            counts(&spline.counts),
            numbers(&spline.knots),
            spline.spacing
        );
        if spline.weights.is_empty() {
            return format!("B_SPLINE_CURVE_WITH_KNOTS('',{base},{knots})");
        }
        format!(
            "(BOUNDED_CURVE() B_SPLINE_CURVE({base}) B_SPLINE_CURVE_WITH_KNOTS({knots}) CURVE() \
             GEOMETRIC_REPRESENTATION_ITEM() RATIONAL_B_SPLINE_CURVE({}) REPRESENTATION_ITEM(''))",
            numbers(&spline.weights)
        )
    }

    fn spline_surface(&mut self, spline: &SplineSurface) -> String {
        let rows: Vec<String> = spline
            .poles
            .iter()
            .map(|row| links(&row.iter().map(|pole| self.point(*pole)).collect::<Vec<_>>()))
            .collect();
        let [form, first, second, crossing] = &spline.words;
        let base = format!(
            "{},{},({}),.{form}.,.{first}.,.{second}.,.{crossing}.",
            spline.degrees[0],
            spline.degrees[1],
            rows.join(",")
        );
        let knots = format!(
            "{},{},{},{},.{}.",
            counts(&spline.counts[0]),
            counts(&spline.counts[1]),
            numbers(&spline.knots[0]),
            numbers(&spline.knots[1]),
            spline.spacing
        );
        if spline.weights.is_empty() {
            return format!("B_SPLINE_SURFACE_WITH_KNOTS('',{base},{knots})");
        }
        format!(
            "(BOUNDED_SURFACE() B_SPLINE_SURFACE({base}) B_SPLINE_SURFACE_WITH_KNOTS({knots}) \
             GEOMETRIC_REPRESENTATION_ITEM() RATIONAL_B_SPLINE_SURFACE({}) \
             REPRESENTATION_ITEM('') SURFACE())",
            listed(spline.weights.iter().map(|row| numbers(row)))
        )
    }

    fn surface(&mut self, index: usize) -> u64 {
        if self.surfaces[index] == 0 {
            self.surfaces[index] = self.new_surface(&self.model.surfaces[index]);
        }
        self.surfaces[index]
    }

    fn new_surface(&mut self, surface: &Surface) -> u64 {
        let record = match surface {
            Surface::Plane(frame) => format!("PLANE('',#{})", self.frame(frame)),
            Surface::Cylinder { frame, radius } => {
                let frame = self.frame(frame);
                format!("CYLINDRICAL_SURFACE('',#{frame},{})", number(*radius))
            }
            Surface::Cone {
                frame,
                radius,
                half,
            } => {
                let frame = self.frame(frame);
                let (radius, half) = (number(*radius), number(*half));
                format!("CONICAL_SURFACE('',#{frame},{radius},{half})")
            }
            Surface::Sphere { frame, radius } => {
                let frame = self.frame(frame);
                format!("SPHERICAL_SURFACE('',#{frame},{})", number(*radius))
            }
            Surface::Torus { frame, radii } => {
                let frame = self.frame(frame);
                let (wide, thin) = (number(radii[0]), number(radii[1]));
                format!("TOROIDAL_SURFACE('',#{frame},{wide},{thin})")
            }
            Surface::Swept { curve, way, pace } => {
                let (curve, way) = (self.curve(curve), self.vector(*way, *pace));
                format!("SURFACE_OF_LINEAR_EXTRUSION('',#{curve},#{way})")
            }
            Surface::Turned { curve, at, axis } => {
                let (curve, at) = (self.curve(curve), self.point(*at));
                let axis = self.way(*axis);
                let axis = self.add(&format!("AXIS1_PLACEMENT('',#{at},{axis})"));
                format!("SURFACE_OF_REVOLUTION('',#{curve},#{axis})")
            }
            Surface::Spline(spline) => self.spline_surface(spline),
        };
        self.add(&record)
    }

    /// Adds the copies of an edge on the surfaces beside it.
    fn beside(&mut self, curve: u64, flat: &Flat) -> u64 {
        if self.space == 0 {
            self.space = self.add(
                "(GEOMETRIC_REPRESENTATION_CONTEXT(2) PARAMETRIC_REPRESENTATION_CONTEXT() \
                 REPRESENTATION_CONTEXT('2D SPACE',''))",
            );
        }
        let mut copies = Vec::new();
        for (surface, curve) in &flat.curves {
            let surface = self.surface(*surface);
            self.flat = true;
            let curve = self.curve(curve);
            self.flat = false;
            let space = self.space;
            let own = self.add(&format!(
                "DEFINITIONAL_REPRESENTATION('',(#{curve}),#{space})"
            ));
            copies.push(self.add(&format!("PCURVE('',#{surface},#{own})")));
        }
        let [kind, word] = &flat.words;
        self.add(&format!("{kind}('',#{curve},{},.{word}.)", links(&copies)))
    }

    fn corner(&mut self, index: usize) -> u64 {
        if self.corners[index] == 0 {
            let place = self.point(self.model.corners[index]);
            self.corners[index] = self.add(&format!("VERTEX_POINT('',#{place})"));
        }
        self.corners[index]
    }

    fn edge(&mut self, index: usize) -> u64 {
        if self.edges[index] == 0 {
            let edge = &self.model.edges[index];
            let (from, to) = (self.corner(edge.from), self.corner(edge.to));
            let mut curve = self.curve(&edge.curve);
            if let Some(flat) = &edge.flat {
                curve = self.beside(curve, flat);
            }
            self.edges[index] = self.add(&format!(
                "EDGE_CURVE('',#{from},#{to},#{curve},{})",
                truth(edge.same)
            ));
        }
        self.edges[index]
    }

    fn face(&mut self, face: &Face) -> u64 {
        let mut bounds = Vec::new();
        for outline in &face.outlines {
            let path = match &outline.path {
                Path::Corner(corner) => {
                    let corner = self.corner(*corner);
                    self.add(&format!("VERTEX_LOOP('',#{corner})"))
                }
                Path::Edges(turns) => {
                    let mut own = Vec::new();
                    for (edge, forward) in turns {
                        let edge = self.edge(*edge);
                        let forward = truth(*forward);
                        own.push(self.add(&format!("ORIENTED_EDGE('',*,*,#{edge},{forward})")));
                    }
                    self.add(&format!("EDGE_LOOP('',{})", links(&own)))
                }
            };
            let kind = if outline.outer {
                "FACE_OUTER_BOUND"
            } else {
                "FACE_BOUND"
            };
            let same = truth(outline.same);
            bounds.push(self.add(&format!("{kind}('',#{path},{same})")));
        }
        let surface = self.surface(face.surface);
        self.add(&format!(
            "ADVANCED_FACE({},{},#{surface},{})",
            text(&face.name),
            links(&bounds),
            truth(face.same)
        ))
    }

    fn shell(&mut self, shell: &Shell) -> u64 {
        let faces: Vec<u64> = shell.faces.iter().map(|face| self.face(face)).collect();
        let kind = if shell.closed {
            "CLOSED_SHELL"
        } else {
            "OPEN_SHELL"
        };
        self.add(&format!("{kind}('',{})", links(&faces)))
    }

    fn oriented(&mut self, shell: &Shell, always: bool) -> u64 {
        let own = self.shell(shell);
        if shell.same && !always {
            return own;
        }
        let kind = if shell.closed {
            "ORIENTED_CLOSED_SHELL"
        } else {
            "ORIENTED_OPEN_SHELL"
        };
        self.add(&format!("{kind}('',*,#{own},{})", truth(shell.same)))
    }

    fn body(&mut self, body: &Body) -> u64 {
        let name = text(&body.name);
        let mut shells = Vec::new();
        for (index, shell) in body.shells.iter().enumerate() {
            shells.push(self.oriented(shell, body.solid && index > 0));
        }
        match shells.as_slice() {
            [outer] if body.solid => self.add(&format!("MANIFOLD_SOLID_BREP({name},#{outer})")),
            [outer, hollows @ ..] if body.solid => self.add(&format!(
                "BREP_WITH_VOIDS({name},#{outer},{})",
                links(hollows)
            )),
            _ => self.add(&format!(
                "SHELL_BASED_SURFACE_MODEL({name},{})",
                links(&shells)
            )),
        }
    }

    fn length_unit(&mut self, factor: f64) -> u64 {
        let prefix = match factor {
            1.0 => ".MILLI.",
            10.0 => ".CENTI.",
            100.0 => ".DECI.",
            1e3 => "$",
            1e6 => ".KILO.",
            _ => {
                let milli = self.length_unit(1.0);
                let measure = self.add(&format!(
                    "LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{milli})",
                    number(factor)
                ));
                let size = self.add("DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.)");
                let name = if factor == 25.4 { "INCH" } else { "UNIT" };
                return self.add(&format!(
                    "(CONVERSION_BASED_UNIT('{name}',#{measure}) LENGTH_UNIT() NAMED_UNIT(#{size}))"
                ));
            }
        };
        self.add(&format!(
            "(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT({prefix},.METRE.))"
        ))
    }

    fn angle_unit(&mut self, factor: f64) -> u64 {
        let radian = self.add("(NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.))");
        if factor == 1.0 {
            return radian;
        }
        let measure = self.add(&format!(
            "PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE({}),#{radian})",
            number(factor)
        ));
        let size = self.add("DIMENSIONAL_EXPONENTS(0.,0.,0.,0.,0.,0.,0.)");
        self.add(&format!(
            "(CONVERSION_BASED_UNIT('DEGREE',#{measure}) NAMED_UNIT(#{size}) PLANE_ANGLE_UNIT())"
        ))
    }
}

impl Export<'_> {
    fn definition(&mut self, name: &str, use_in: u64) -> u64 {
        let name = text(name);
        let context = self.add(&format!("PRODUCT_CONTEXT('',#{use_in},'mechanical')"));
        let product = self.add(&format!("PRODUCT({name},{name},'',(#{context}))"));
        self.add(&format!(
            "PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{product}))"
        ));
        let formation = self.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
        let context = self.add(&format!(
            "PRODUCT_DEFINITION_CONTEXT('part definition',#{use_in},'design')"
        ));
        self.add(&format!(
            "PRODUCT_DEFINITION('design','',#{formation},#{context})"
        ))
    }

    fn context(&mut self) -> u64 {
        let units = self.model.units;
        let length = self.length_unit(units.length);
        let angle = self.angle_unit(units.angle);
        let solid = self.add("(NAMED_UNIT(*) SI_UNIT($,.STERADIAN.) SOLID_ANGLE_UNIT())");
        let near = self.add(&format!(
            "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{length},'distance_accuracy_value','')",
            number(units.near)
        ));
        self.add(&format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{near})) \
             GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle},#{solid})) \
             REPRESENTATION_CONTEXT('','3D'))"
        ))
    }
}

/// The model as the text of a STEP file.
pub fn write(model: &Model) -> String {
    let mut export = Export {
        model,
        out: String::new(),
        last: 0,
        corners: vec![0; model.corners.len()],
        edges: vec![0; model.edges.len()],
        surfaces: vec![0; model.surfaces.len()],
        flat: false,
        space: 0,
    };
    let name = text(&model.name);
    export.out.push_str(&format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('LatticeAI model'),'2;1');\n\
         FILE_NAME({name},'1970-01-01T00:00:00',(''),(''),'LatticeAI','LatticeAI','');\n\
         FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));\nENDSEC;\nDATA;\n"
    ));
    let use_in =
        export.add("APPLICATION_CONTEXT('core data for automotive mechanical design processes')");
    export.add(&format!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{use_in})"
    ));
    let single = [Product {
        name: model.name.clone(),
        bodies: (0..model.bodies.len()).collect(),
        uses: Vec::new(),
    }];
    let products = if model.products.is_empty() {
        &single[..]
    } else {
        &model.products
    };
    let definitions: Vec<u64> = products
        .iter()
        .map(|product| export.definition(&product.name, use_in))
        .collect();
    let context = export.context();
    let bodies: Vec<u64> = model.bodies.iter().map(|body| export.body(body)).collect();
    let places: Vec<Vec<[u64; 2]>> = products
        .iter()
        .map(|product| {
            let own = product.uses.iter();
            own.map(|own| [export.frame(&own.inside), export.frame(&own.outside)])
                .collect()
        })
        .collect();
    let mut frames = vec![Vec::new(); products.len()];
    for (index, product) in products.iter().enumerate() {
        for (own, [inside, outside]) in product.uses.iter().zip(&places[index]) {
            frames[own.product].push(*inside);
            frames[index].push(*outside);
        }
    }
    let mut shapes = Vec::new();
    for (index, product) in products.iter().enumerate() {
        let solids = product
            .bodies
            .iter()
            .filter(|own| model.bodies[**own].solid);
        let kind = match (solids.count(), product.bodies.len()) {
            (_, 0) => "SHAPE_REPRESENTATION",
            (solids, all) if solids == all => "ADVANCED_BREP_SHAPE_REPRESENTATION",
            (0, _) => "MANIFOLD_SURFACE_SHAPE_REPRESENTATION",
            _ => "SHAPE_REPRESENTATION",
        };
        let own = product.bodies.iter().map(|body| bodies[*body]);
        let items: Vec<u64> = own.chain(frames[index].iter().copied()).collect();
        let whole = export.add(&format!("{kind}('',{},#{context})", links(&items)));
        let definition = definitions[index];
        let shape = export.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
        export.add(&format!(
            "SHAPE_DEFINITION_REPRESENTATION(#{shape},#{whole})"
        ));
        shapes.push(whole);
    }
    let mut count = 0;
    for (index, product) in products.iter().enumerate() {
        for (own, [inside, outside]) in product.uses.iter().zip(&places[index]) {
            count += 1;
            let turn = export.add(&format!(
                "ITEM_DEFINED_TRANSFORMATION('','',#{inside},#{outside})"
            ));
            let (part, whole) = (shapes[own.product], shapes[index]);
            let relation = export.add(&format!(
                "(REPRESENTATION_RELATIONSHIP('','',#{part},#{whole}) \
                 REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{turn}) \
                 SHAPE_REPRESENTATION_RELATIONSHIP())"
            ));
            let (part, whole) = (definitions[own.product], definitions[index]);
            let usage = export.add(&format!(
                "NEXT_ASSEMBLY_USAGE_OCCURRENCE('{count}',{},'',#{whole},#{part},$)",
                text(&own.name)
            ));
            let shape = export.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{usage})"));
            export.add(&format!(
                "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{relation},#{shape})"
            ));
        }
    }
    export.out.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
    export.out
}

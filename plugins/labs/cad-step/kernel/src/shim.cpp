#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepBndLib.hxx>
#include <BRepBuilderAPI_MakeVertex.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepExtrema_DistShapeShape.hxx>
#include <BRepFilletAPI_MakeChamfer.hxx>
#include <BRepFilletAPI_MakeFillet.hxx>
#include <BRepGProp.hxx>
#include <BRep_Tool.hxx>
#include <Bnd_Box.hxx>
#include <GProp_GProps.hxx>
#include <Geom2d_Curve.hxx>
#include <Interface_Static.hxx>
#include <Message.hxx>
#include <Message_Messenger.hxx>
#include <STEPConstruct.hxx>
#include <STEPControl_Controller.hxx>
#include <STEPControl_Reader.hxx>
#include <STEPControl_Writer.hxx>
#include <Standard_Failure.hxx>
#include <Standard_Type.hxx>
#include <StepData_StepModel.hxx>
#include <StepRepr_RepresentationItem.hxx>
#include <StepShape_AdvancedFace.hxx>
#include <TCollection_HAsciiString.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopTools_IndexedDataMapOfShapeListOfShape.hxx>
#include <TopTools_IndexedMapOfShape.hxx>
#include <TopTools_ListOfShape.hxx>
#include <TopTools_ShapeMapHasher.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <TransferBRep.hxx>
#include <Transfer_TransientProcess.hxx>
#include <XSControl_TransferReader.hxx>
#include <XSControl_TransferWriter.hxx>
#include <XSControl_WorkSession.hxx>
#include <gp_Pnt2d.hxx>

#include <cmath>
#include <sstream>
#include <stdexcept>
#include <string>
#include <vector>

struct CadAnswer {
  bool good = false;
  std::string text;
  std::vector<double> numbers;
};

#if defined(__ELF__)
// WHY: some lists of the library let go of types at exit, so the list of all types has to go last.
__attribute__((init_priority(101))) static const Handle(Standard_Type) firstType = STANDARD_TYPE(Standard_Transient);
#endif

namespace {

using Names = NCollection_DataMap<TopoDS_Shape, TCollection_AsciiString, TopTools_ShapeMapHasher>;

struct Solids {
  TopoDS_Shape shape;
  Names names;
};

void quiet() {
  Message::DefaultMessenger()->ChangePrinters().Clear();
  STEPControl_Controller::Init();
  Interface_Static::SetIVal("write.surfacecurve.mode", 0);
  Interface_Static::SetIVal("write.precision.mode", 1);
  Interface_Static::SetCVal("xstep.cascade.unit", "MM");
  Interface_Static::SetCVal("write.step.unit", "MM");
}

Solids read(const char *text, size_t length) {
  std::istringstream input(std::string(text, length));
  STEPControl_Reader reader;
  if (reader.ReadStream("model", input) != IFSelect_RetDone)
    throw std::runtime_error("the kernel cannot read the bodies");
  reader.TransferRoots();
  Solids own;
  own.shape = reader.OneShape();
  if (own.shape.IsNull())
    throw std::runtime_error("the kernel finds no body");
  const Handle(Transfer_TransientProcess) &process = reader.WS()->TransferReader()->TransientProcess();
  const Handle(StepData_StepModel) model = reader.StepModel();
  for (int index = 1; index <= model->NbEntities(); ++index) {
    Handle(StepShape_AdvancedFace) face = Handle(StepShape_AdvancedFace)::DownCast(model->Value(index));
    if (face.IsNull() || face->Name().IsNull())
      continue;
    const TopoDS_Shape shape = TransferBRep::ShapeResult(process, face);
    if (!shape.IsNull())
      own.names.Bind(shape, face->Name()->String());
  }
  return own;
}

TopTools_ListOfShape solids(const TopoDS_Shape &shape) {
  TopTools_ListOfShape all;
  for (TopExp_Explorer own(shape, TopAbs_SOLID); own.More(); own.Next())
    all.Append(own.Current());
  return all;
}

template <class Step> void follow(Step &step, const Solids &from, Solids &to) {
  for (TopExp_Explorer own(from.shape, TopAbs_FACE); own.More(); own.Next()) {
    const TopoDS_Shape &face = own.Current();
    const TCollection_AsciiString *name = from.names.Seek(face);
    if (name == nullptr || step.IsDeleted(face))
      continue;
    const TopTools_ListOfShape &later = step.Modified(face);
    if (later.IsEmpty() && !to.names.IsBound(face))
      to.names.Bind(face, *name);
    for (const TopoDS_Shape &next : later)
      if (!to.names.IsBound(next))
        to.names.Bind(next, *name);
  }
}

double volume(const TopoDS_Shape &shape) {
  GProp_GProps props;
  BRepGProp::VolumeProperties(shape, props, 1e-9, true);
  return props.Mass();
}

CadAnswer write(const Solids &own) {
  if (!BRepCheck_Analyzer(own.shape).IsValid())
    throw std::runtime_error("the step gives a body that does not close");
  CadAnswer answer;
  STEPControl_Writer writer;
  for (const TopoDS_Shape &solid : solids(own.shape)) {
    const double size = volume(solid);
    if (!(size > 0))
      throw std::runtime_error("the step turns a body inside out");
    answer.numbers.push_back(size);
    if (writer.Transfer(solid, STEPControl_ManifoldSolidBrep) != IFSelect_RetDone)
      throw std::runtime_error("the kernel cannot write the bodies");
  }
  const Handle(Transfer_FinderProcess) process = writer.WS()->TransferWriter()->FinderProcess();
  for (TopExp_Explorer face(own.shape, TopAbs_FACE); face.More(); face.Next()) {
    const TCollection_AsciiString *name = own.names.Seek(face.Current());
    const Handle(StepRepr_RepresentationItem) item = STEPConstruct::FindEntity(process, face.Current());
    if (!item.IsNull())
      item->SetName(new TCollection_HAsciiString(name == nullptr ? TCollection_AsciiString() : *name));
  }
  if (!answer.numbers.empty()) {
    std::ostringstream out;
    if (writer.WriteStream(out) != IFSelect_RetDone)
      throw std::runtime_error("the kernel cannot write the bodies");
    answer.text = out.str();
  }
  answer.good = true;
  return answer;
}

bool normal(const TopoDS_Edge &edge, const TopoDS_Face &face, gp_Vec &out) {
  double from = 0, to = 0;
  const Handle(Geom2d_Curve) curve = BRep_Tool::CurveOnSurface(edge, face, from, to);
  if (curve.IsNull())
    return false;
  const gp_Pnt2d place = curve->Value((from + to) / 2);
  gp_Pnt at;
  gp_Vec one, two;
  BRepAdaptor_Surface(face).D1(place.X(), place.Y(), at, one, two);
  out = one.Crossed(two);
  if (out.Magnitude() < 1e-12)
    return false;
  out.Normalize();
  if (face.Orientation() == TopAbs_REVERSED)
    out.Reverse();
  return true;
}

bool sharp(const TopoDS_Edge &edge, const TopTools_ListOfShape &faces) {
  if (BRep_Tool::Degenerated(edge) || faces.Extent() != 2 || faces.First().IsSame(faces.Last()))
    return false;
  gp_Vec one, two;
  if (!normal(edge, TopoDS::Face(faces.First()), one) || !normal(edge, TopoDS::Face(faces.Last()), two))
    return true;
  return one.Dot(two) < 0 || one.Crossed(two).Magnitude() > 1e-4;
}

std::vector<TopoDS_Edge> find(const TopoDS_Shape &shape, const double *places, size_t count) {
  TopTools_IndexedDataMapOfShapeListOfShape beside;
  TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, beside);
  std::vector<Bnd_Box> boxes(beside.Extent());
  for (int index = 1; index <= beside.Extent(); ++index) {
    BRepBndLib::Add(beside.FindKey(index), boxes[index - 1]);
    boxes[index - 1].Enlarge(1e-4);
  }
  std::vector<TopoDS_Edge> found;
  TopTools_IndexedMapOfShape taken;
  for (size_t own = 0; own < count; ++own) {
    const gp_Pnt place(places[3 * own], places[3 * own + 1], places[3 * own + 2]);
    const TopoDS_Vertex corner = BRepBuilderAPI_MakeVertex(place);
    double least = 1e-4;
    int best = 0;
    for (int index = 1; index <= beside.Extent(); ++index) {
      if (boxes[index - 1].IsOut(place))
        continue;
      BRepExtrema_DistShapeShape away(corner, beside.FindKey(index));
      if (away.IsDone() && away.Value() < least) {
        least = away.Value();
        best = index;
      }
    }
    if (best == 0)
      throw std::runtime_error("the kernel does not find an edge again");
    if (sharp(TopoDS::Edge(beside.FindKey(best)), beside.FindFromIndex(best)) &&
        taken.Add(beside.FindKey(best)) > 0)
      found.push_back(TopoDS::Edge(beside.FindKey(best)));
  }
  if (found.empty())
    throw std::runtime_error("none of the edges is sharp");
  return found;
}

template <class Step> CadAnswer finish(Step &step, const Solids &from) {
  step.Build();
  if (!step.IsDone())
    throw std::runtime_error("the radius does not fit at these edges");
  Solids to;
  to.shape = step.Shape();
  follow(step, from, to);
  return write(to);
}

template <class Work> CadAnswer *guard(const Work &work) {
  CadAnswer *answer = new CadAnswer;
  try {
    quiet();
    *answer = work();
  } catch (const Standard_Failure &failure) {
    answer->text = std::string("the kernel gave up: ") + failure.DynamicType()->Name();
  } catch (const std::exception &failure) {
    answer->text = failure.what();
  } catch (...) {
    answer->text = "the kernel gave up";
  }
  return answer;
}

} // namespace

extern "C" {

CadAnswer *cad_carve(const char *base, size_t base_length, const char *tool, size_t tool_length) {
  return guard([&] {
    const Solids one = read(base, base_length), two = read(tool, tool_length);
    BRepAlgoAPI_Cut cut;
    cut.SetArguments(solids(one.shape));
    cut.SetTools(solids(two.shape));
    cut.SetRunParallel(false);
    cut.Build();
    if (!cut.IsDone() || cut.HasErrors())
      throw std::runtime_error("the bodies cannot be taken away from each other");
    Solids to;
    to.shape = cut.Shape();
    follow(cut, one, to);
    follow(cut, two, to);
    return write(to);
  });
}

CadAnswer *cad_round(const char *base, size_t length, const double *places, size_t count, double radius,
                     int bevel) {
  return guard([&] {
    const Solids own = read(base, length);
    const std::vector<TopoDS_Edge> edges = find(own.shape, places, count);
    if (bevel != 0) {
      BRepFilletAPI_MakeChamfer step(own.shape);
      for (const TopoDS_Edge &edge : edges)
        if (step.Contour(edge) == 0)
          step.Add(radius, edge);
      return finish(step, own);
    }
    BRepFilletAPI_MakeFillet step(own.shape);
    for (const TopoDS_Edge &edge : edges)
      if (step.Contour(edge) == 0)
        step.Add(radius, edge);
    return finish(step, own);
  });
}

CadAnswer *cad_measure(const char *text, size_t length) {
  return guard([&] {
    const Solids own = read(text, length);
    GProp_GProps area;
    BRepGProp::SurfaceProperties(own.shape, area, 1e-9);
    GProp_GProps mass;
    BRepGProp::VolumeProperties(own.shape, mass, 1e-9);
    const gp_Pnt middle = mass.CentreOfMass();
    CadAnswer answer;
    answer.numbers = {double(solids(own.shape).Extent()), mass.Mass(), area.Mass(), middle.X(), middle.Y(),
                      middle.Z(), BRepCheck_Analyzer(own.shape).IsValid() ? 1.0 : 0.0};
    answer.good = true;
    return answer;
  });
}

int cad_good(const CadAnswer *answer) { return answer->good ? 1 : 0; }

const char *cad_text(const CadAnswer *answer, size_t *length) {
  *length = answer->text.size();
  return answer->text.data();
}

const double *cad_numbers(const CadAnswer *answer, size_t *count) {
  *count = answer->numbers.size();
  return answer->numbers.data();
}

void cad_free(CadAnswer *answer) { delete answer; }
}

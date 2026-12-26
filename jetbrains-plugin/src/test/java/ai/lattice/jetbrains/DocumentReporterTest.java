package ai.lattice.jetbrains;

import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.intellij.openapi.application.WriteAction;
import com.intellij.openapi.command.WriteCommandAction;
import com.intellij.openapi.fileEditor.FileDocumentManager;
import com.intellij.openapi.fileEditor.FileEditorManager;
import com.intellij.openapi.util.Disposer;
import com.intellij.openapi.vfs.VfsUtil;
import com.intellij.openapi.vfs.VirtualFile;
import com.intellij.testFramework.HeavyPlatformTestCase;
import com.intellij.testFramework.TestApplicationManager;
import com.sun.net.httpserver.HttpServer;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Map;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

public final class DocumentReporterTest extends HeavyPlatformTestCase {
  private record Told(String authorization, JsonObject body) {}

  private final BlockingQueue<Told> told = new LinkedBlockingQueue<>();
  private HttpServer host;
  private Path discovery;
  private DocumentReporter reporter;

  @Override
  protected void setUp() throws Exception {
    // WHY: the reporter of the IDE lives as long as the IDE, which the check for leaks must know.
    TestApplicationManager.getInstance();
    DocumentReporter.get();
    super.setUp();
    host = HttpServer.create(new InetSocketAddress(InetAddress.getLoopbackAddress(), 0), 0);
    host.createContext(
        "/api/documents/reports",
        exchange -> {
          String text = new String(exchange.getRequestBody().readAllBytes(), StandardCharsets.UTF_8);
          String key = exchange.getRequestHeaders().getFirst("Authorization");
          told.add(new Told(key, JsonParser.parseString(text).getAsJsonObject()));
          exchange.sendResponseHeaders(200, -1);
          exchange.close();
        });
    host.start();
    discovery = createTempDir("lattice").toPath().resolve("host.json");
    int port = host.getAddress().getPort();
    write(port, "http://127.0.0.1:" + port);
    reporter = new DocumentReporter(() -> discovery);
    Disposer.register(getTestRootDisposable(), reporter);
  }

  @Override
  protected void tearDown() throws Exception {
    try {
      reporter.turn(false);
      host.stop(0);
      FileEditorManager editors = FileEditorManager.getInstance(getProject());
      for (VirtualFile file : editors.getOpenFiles()) {
        editors.closeFile(file);
      }
      Disposer.dispose(reporter);
    } catch (Throwable error) {
      addSuppressedException(error);
    } finally {
      super.tearDown();
    }
  }

  private void write(int port, String origin) throws Exception {
    Files.writeString(
        discovery,
        "{\"schema\":\"lattice.host.v1\",\"origin\":\"%s\",\"port\":%d,\"token\":\"made-up\"}"
            .formatted(origin, port));
  }

  private VirtualFile open(String name, String text) throws Exception {
    VirtualFile base = getOrCreateProjectBaseDir();
    VirtualFile file =
        WriteAction.computeAndWait(
            () -> {
              VirtualFile made = base.createChildData(this, name);
              VfsUtil.saveText(made, text);
              return made;
            });
    FileEditorManager.getInstance(getProject()).openFile(file, true);
    return file;
  }

  private JsonObject next() throws Exception {
    Told next = told.poll(10, TimeUnit.SECONDS);
    assertNotNull("nothing was told", next);
    assertEquals("Bearer made-up", next.authorization());
    assertEquals("jetbrains", next.body().get("client").getAsString());
    return next.body();
  }

  public void testNothingIsToldBeforeTheOwnerSwitchesItOn() throws Exception {
    open("비밀.txt", "text");
    assertFalse(DocumentReporter.isOn());
    assertFalse(reporter.report(getProject()).get(10, TimeUnit.SECONDS));
    assertTrue(told.isEmpty());
  }

  public void testTheOpenFileIsToldTheWayTheCheckReadsIt() throws Exception {
    VirtualFile file = open("새 메모.txt", "first");
    reporter.turn(true);
    assertTrue(reporter.report(getProject()).get(10, TimeUnit.SECONDS));
    JsonObject first = next().getAsJsonObject("document");
    assertEquals(file.toNioPath().toUri().toString(), first.get("file").getAsString());
    assertEquals(OpenDocument.digest("first"), first.get("sha256").getAsString());
    assertFalse(first.get("unsaved").getAsBoolean());
    String folder = first.getAsJsonArray("folders").get(0).getAsString();
    assertTrue(folder, first.get("file").getAsString().startsWith(folder));
    assertFalse("the content is never told", first.toString().contains("first"));

    JsonObject pack =
        JsonParser.parseString(Files.readString(Path.of(System.getProperty("lattice.pack"))))
            .getAsJsonObject();
    JsonObject input = null;
    for (JsonElement action : pack.getAsJsonArray("actions")) {
      if ("editor".equals(action.getAsJsonObject().get("name").getAsString())) {
        input = action.getAsJsonObject().getAsJsonObject("input");
      }
    }
    assertNotNull(input);
    JsonObject known = input.getAsJsonObject("properties");
    first.keySet().forEach(name -> assertTrue(name, known.has(name)));
    for (JsonElement name : input.getAsJsonArray("required")) {
      assertTrue(name.getAsString(), "editor".equals(name.getAsString()) || first.has(name.getAsString()));
    }

    var document = FileDocumentManager.getInstance().getDocument(file);
    WriteCommandAction.runWriteCommandAction(getProject(), () -> document.setText("second"));
    assertTrue(reporter.report(getProject()).get(10, TimeUnit.SECONDS));
    JsonObject second = next().getAsJsonObject("document");
    assertTrue(second.get("unsaved").getAsBoolean());
    assertEquals(OpenDocument.digest("second"), second.get("sha256").getAsString());
    assertTrue(second.get("revision").getAsLong() >= first.get("revision").getAsLong());

    reporter.turn(false);
    JsonObject last = next();
    assertFalse(last.get("on").getAsBoolean());
    assertFalse(last.has("document"));
  }

  public void testAnotherComputerIsNeverTold() throws Exception {
    open("a.txt", "text");
    int port = host.getAddress().getPort();
    write(port, "http://192.0.2.1:" + port);
    reporter.turn(true);
    assertFalse(reporter.report(getProject()).get(10, TimeUnit.SECONDS));
    write(port, "http://127.0.0.1:" + (port - 1));
    assertFalse(reporter.report(getProject()).get(10, TimeUnit.SECONDS));
    Files.writeString(discovery, "[]");
    assertFalse(reporter.report(getProject()).get(10, TimeUnit.SECONDS));
    assertTrue(told.isEmpty());
    assertEquals(discovery, HostAddress.place(Map.of("LATTICEAI_HOST_DISCOVERY", discovery.toString())));
  }
}

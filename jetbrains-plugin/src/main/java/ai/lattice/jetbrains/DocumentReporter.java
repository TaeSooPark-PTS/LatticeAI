package ai.lattice.jetbrains;

import com.google.gson.JsonObject;
import com.intellij.ide.util.PropertiesComponent;
import com.intellij.openapi.Disposable;
import com.intellij.openapi.application.ApplicationManager;
import com.intellij.openapi.application.ModalityState;
import com.intellij.openapi.components.Service;
import com.intellij.openapi.diagnostic.Logger;
import com.intellij.openapi.editor.EditorFactory;
import com.intellij.openapi.editor.event.DocumentEvent;
import com.intellij.openapi.editor.event.DocumentListener;
import com.intellij.openapi.project.Project;
import com.intellij.openapi.wm.IdeFocusManager;
import com.intellij.openapi.wm.IdeFrame;
import com.intellij.util.concurrency.AppExecutorUtil;
import java.io.IOException;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.file.Path;
import java.time.Duration;
import java.util.Optional;
import java.util.concurrent.Future;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Supplier;
import org.jetbrains.annotations.NotNull;

@Service(Service.Level.APP)
public final class DocumentReporter implements Disposable {
  private static final Logger LOG = Logger.getInstance(DocumentReporter.class);
  private static final String SETTING = "ai.lattice.checkDocuments";
  private static final String PATH = "/api/documents/reports";
  private static final long HEARTBEAT_SECONDS = 60;
  private static final long SETTLE_MILLIS = 500;
  private static final Duration PATIENCE = Duration.ofSeconds(5);

  private final ScheduledExecutorService worker =
      AppExecutorUtil.createBoundedScheduledExecutorService("Lattice AI", 1);
  private final HttpClient http =
      HttpClient.newBuilder()
          .connectTimeout(PATIENCE)
          .followRedirects(HttpClient.Redirect.NEVER)
          .proxy(HttpClient.Builder.NO_PROXY)
          .build();
  private final AtomicBoolean waiting = new AtomicBoolean();
  private final Supplier<Path> place;

  public DocumentReporter() {
    this(() -> HostAddress.place(System.getenv()));
  }

  DocumentReporter(Supplier<Path> place) {
    this.place = place;
    worker.scheduleWithFixedDelay(
        this::now, HEARTBEAT_SECONDS, HEARTBEAT_SECONDS, TimeUnit.SECONDS);
    EditorFactory.getInstance()
        .getEventMulticaster()
        .addDocumentListener(
            new DocumentListener() {
              @Override
              public void documentChanged(@NotNull DocumentEvent event) {
                soon();
              }
            },
            this);
  }

  static DocumentReporter get() {
    return ApplicationManager.getApplication().getService(DocumentReporter.class);
  }

  static boolean isOn() {
    return PropertiesComponent.getInstance().getBoolean(SETTING, false);
  }

  void turn(boolean on) {
    PropertiesComponent.getInstance().setValue(SETTING, on, false);
    if (on) {
      now();
    } else {
      worker.execute(() -> tell(body(false, null)));
    }
  }

  private void soon() {
    if (isOn() && waiting.compareAndSet(false, true)) {
      worker.schedule(
          () -> {
            waiting.set(false);
            now();
          },
          SETTLE_MILLIS,
          TimeUnit.MILLISECONDS);
    }
  }

  void now() {
    if (!isOn()) {
      return;
    }
    ApplicationManager.getApplication()
        .invokeLater(
            () -> {
              IdeFrame frame = IdeFocusManager.getGlobalInstance().getLastFocusedFrame();
              Project project = frame == null ? null : frame.getProject();
              if (project != null && ApplicationManager.getApplication().isActive()) {
                report(project);
              }
            },
            ModalityState.any());
  }

  Future<Boolean> report(Project project) {
    OpenDocument document = project.isDisposed() ? null : OpenDocument.of(project);
    return worker.submit(() -> isOn() && tell(body(true, document)));
  }

  static JsonObject body(boolean on, OpenDocument document) {
    JsonObject body = new JsonObject();
    body.addProperty("client", "jetbrains");
    body.addProperty("on", on);
    if (document != null) {
      body.add("document", document.told());
    }
    return body;
  }

  private boolean tell(JsonObject body) {
    Optional<HostAddress> host = HostAddress.read(place.get());
    if (host.isEmpty()) {
      return false;
    }
    HttpRequest.Builder request =
        HttpRequest.newBuilder(host.get().origin().resolve(PATH))
            .timeout(PATIENCE)
            .header("Content-Type", "application/json")
            .POST(HttpRequest.BodyPublishers.ofString(body.toString()));
    if (!host.get().token().isEmpty()) {
      request.header("Authorization", "Bearer " + host.get().token());
    }
    try {
      int status = http.send(request.build(), HttpResponse.BodyHandlers.discarding()).statusCode();
      if (status != 200) {
        LOG.info("Lattice AI answered a report with " + status);
      }
      return status == 200;
    } catch (IOException error) {
      LOG.info("Lattice AI could not be reached: " + error.getMessage());
    } catch (InterruptedException error) {
      Thread.currentThread().interrupt();
    }
    return false;
  }

  @Override
  public void dispose() {
    worker.shutdownNow();
  }
}

package ai.lattice.jetbrains;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.intellij.ide.trustedProjects.TrustedProjects;
import com.intellij.openapi.editor.Document;
import com.intellij.openapi.fileEditor.FileDocumentManager;
import com.intellij.openapi.fileEditor.FileEditor;
import com.intellij.openapi.fileEditor.FileEditorManager;
import com.intellij.openapi.project.Project;
import com.intellij.openapi.roots.ProjectRootManager;
import com.intellij.openapi.vfs.VirtualFile;
import com.intellij.openapi.wm.ToolWindowManager;
import com.intellij.xdebugger.XDebuggerManager;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

record OpenDocument(
    String file,
    long revision,
    CharSequence text,
    String language,
    boolean unsaved,
    boolean trusted,
    List<String> folders,
    List<String> places) {
  private static final int MOST_FOLDERS = 100;

  static OpenDocument of(Project project) {
    FileEditor editor = FileEditorManager.getInstance(project).getSelectedEditor();
    VirtualFile file = editor == null ? null : editor.getFile();
    FileDocumentManager documents = FileDocumentManager.getInstance();
    Document document = file == null ? null : documents.getDocument(file);
    if (document == null) {
      return null;
    }
    return new OpenDocument(
        address(file),
        System.currentTimeMillis(),
        document.getImmutableCharSequence(),
        file.getFileType().getName().toLowerCase(Locale.ROOT),
        documents.isDocumentUnsaved(document),
        TrustedProjects.isProjectTrusted(project),
        folders(project),
        places(project, file));
  }

  private static String address(VirtualFile file) {
    return file.isInLocalFileSystem() ? file.toNioPath().toUri().toString() : file.getUrl();
  }

  private static List<String> folders(Project project) {
    Set<String> folders = new LinkedHashSet<>();
    if (project.getBasePath() != null) {
      folders.add(java.nio.file.Path.of(project.getBasePath()).toUri().toString());
    }
    for (VirtualFile root : ProjectRootManager.getInstance(project).getContentRoots()) {
      folders.add(address(root));
    }
    return folders.stream().limit(MOST_FOLDERS).toList();
  }

  private static List<String> places(Project project, VirtualFile file) {
    List<String> places = new ArrayList<>();
    if ("Terminal".equals(ToolWindowManager.getInstance(project).getActiveToolWindowId())) {
      places.add("terminal");
    }
    if ("ipynb".equals(file.getExtension())) {
      places.add("notebook");
    }
    if (XDebuggerManager.getInstance(project).getCurrentSession() != null) {
      places.add("debugger");
    }
    return places;
  }

  JsonObject told() {
    JsonObject told = new JsonObject();
    told.addProperty("file", file);
    told.addProperty("revision", revision);
    told.addProperty("sha256", digest(text));
    told.addProperty("language", language);
    told.addProperty("unsaved", unsaved);
    told.addProperty("trusted", trusted);
    told.add("folders", list(folders));
    told.add("places", list(places));
    return told;
  }

  private static JsonArray list(List<String> words) {
    JsonArray list = new JsonArray();
    words.forEach(list::add);
    return list;
  }

  static String digest(CharSequence text) {
    try {
      MessageDigest digest = MessageDigest.getInstance("SHA-256");
      byte[] bytes = text.toString().getBytes(StandardCharsets.UTF_8);
      return HexFormat.of().formatHex(digest.digest(bytes));
    } catch (NoSuchAlgorithmException error) {
      throw new IllegalStateException(error);
    }
  }
}

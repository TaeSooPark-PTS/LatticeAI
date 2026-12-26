package ai.lattice.jetbrains;

import com.intellij.openapi.fileEditor.FileEditorManagerEvent;
import com.intellij.openapi.fileEditor.FileEditorManagerListener;
import org.jetbrains.annotations.NotNull;

final class OpenFileListener implements FileEditorManagerListener {
  @Override
  public void selectionChanged(@NotNull FileEditorManagerEvent event) {
    DocumentReporter.get().now();
  }
}

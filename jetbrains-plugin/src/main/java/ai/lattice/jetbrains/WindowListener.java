package ai.lattice.jetbrains;

import com.intellij.openapi.application.ApplicationActivationListener;
import com.intellij.openapi.wm.IdeFrame;
import org.jetbrains.annotations.NotNull;

final class WindowListener implements ApplicationActivationListener {
  @Override
  public void applicationActivated(@NotNull IdeFrame frame) {
    DocumentReporter.get().now();
  }
}

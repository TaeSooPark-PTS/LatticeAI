import * as vscode from "vscode";

const tokenKey = "ltcai.authToken";

export async function migrateAuthToken(
  secrets: vscode.SecretStorage,
  config: vscode.WorkspaceConfiguration
): Promise<string | undefined> {
  const legacy = config.inspect<string>("authToken");
  let token = (await secrets.get(tokenKey))?.trim();
  const oldToken = (legacy?.workspaceFolderValue ?? legacy?.workspaceValue ?? legacy?.globalValue)?.trim();
  if (!token && oldToken) {
    await secrets.store(tokenKey, oldToken);
    token = oldToken;
  }
  if (legacy?.workspaceFolderValue !== undefined) {
    await config.update("authToken", undefined, vscode.ConfigurationTarget.WorkspaceFolder);
  }
  if (legacy?.workspaceValue !== undefined) {
    await config.update("authToken", undefined, vscode.ConfigurationTarget.Workspace);
  }
  if (legacy?.globalValue !== undefined) {
    await config.update("authToken", undefined, vscode.ConfigurationTarget.Global);
  }
  return token;
}

export function registerAuthTokenCommands(
  context: vscode.ExtensionContext,
  migrate: () => Promise<void>
): void {
  context.subscriptions.push(
    vscode.commands.registerCommand("ltcai.migrateAuthToken", async () => {
      await migrate();
      vscode.window.showInformationMessage("Lattice AI: Legacy token settings checked.");
    }),
    vscode.commands.registerCommand("ltcai.setAuthToken", async () => {
      const value = await vscode.window.showInputBox({
        prompt: "Enter a Bearer token. Submit an empty value to clear the saved token.",
        password: true,
        ignoreFocusOut: true,
      });
      if (value === undefined) return;
      await migrate();
      const token = value.trim();
      if (token) await context.secrets.store(tokenKey, token);
      else await context.secrets.delete(tokenKey);
    })
  );
}

export async function savedAuthToken(secrets: vscode.SecretStorage): Promise<string | undefined> {
  return (await secrets.get(tokenKey))?.trim() || process.env.LATTICEAI_API_TOKEN?.trim() || undefined;
}

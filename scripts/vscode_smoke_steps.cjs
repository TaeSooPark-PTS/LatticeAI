const path = require("node:path");
const vscode = require("vscode");

exports.run = async () => {
  const told = async (step) => {
    const answer = await fetch(`${process.env.LATTICE_SMOKE}/step/${step}`, { method: "POST" });
    if (!answer.ok) throw Error(await answer.text());
  };
  const setting = (on) => vscode.workspace.getConfiguration("ltcai").update("checkDocuments", on, vscode.ConfigurationTarget.Global);
  const show = async (file) => vscode.window.showTextDocument(await vscode.workspace.openTextDocument(file), { preview: false });
  const folder = vscode.workspace.workspaceFolders[0].uri.fsPath;

  const editor = await show(path.join(folder, "app.py"));
  await new Promise((done) => setTimeout(done, 2_000));
  await told("nothing before the switch");
  await setting(true);
  await told("the open file");
  await editor.edit((edit) => edit.insert(new vscode.Position(0, 0), "# changed\n"));
  await told("the change");
  await show(path.join(folder, ".vscode", "tasks.json"));
  await told("a file that runs programs");
  await show(process.env.LATTICE_SMOKE_OUTSIDE);
  await told("a file outside the folder");
  await show(path.join(folder, "app.py"));
  const terminal = vscode.window.createTerminal("smoke");
  terminal.show();
  await told("a terminal");
  terminal.dispose();
  await setting(false);
  await told("the end");
};

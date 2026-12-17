const { execFileSync } = require("node:child_process");

class GoldenEval {
  constructor(executable = "agent-golden-eval") {
    this.executable = executable;
  }

  run(...args) {
    return execFileSync(this.executable, args, {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  }

  evaluate(store, kit, judgeCommand) {
    const args = ["evaluate", "--store", store];
    if (kit !== undefined) args.push("--kit", kit);
    if (judgeCommand !== undefined) args.push("--judge-command", judgeCommand);
    return JSON.parse(this.run(...args));
  }

  ingest(input, store) {
    return this.run("ingest", "--input", input, "--store", store);
  }

  bundle(store) {
    return JSON.parse(this.run("bundle", "--store", store));
  }

  cluster(store) {
    return JSON.parse(this.run("cluster", "--store", store));
  }

  snapshot(store) {
    return this.run("snapshot", "--store", store);
  }

  daily(store) {
    return JSON.parse(this.run("daily", "--store", store));
  }

  graduate(store) {
    return JSON.parse(this.run("graduate", "--store", store));
  }

  exportDag(store) {
    return this.run("export-dag", "--store", store);
  }
}

module.exports = { GoldenEval };

#!/usr/bin/env node
// Generate Prometheus tests from the deployed rule and dashboard expressions.
// Run the resulting health.test.json with the pinned Prometheus promtool.
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const output = resolve(process.argv[2] ?? ".local/health-monitoring/tests");
mkdirSync(output, { recursive: true });
copyFileSync(
  resolve(root, "infra/local/prometheus-rules/mako-cloud-alerts.yaml"),
  resolve(output, "rules.yaml"),
);
const dashboards = ["service-health", "public-beta-operations"].map((name) =>
  JSON.parse(readFileSync(resolve(root, `infra/local/grafana/dashboards/${name}.json`), "utf8")),
);
const services = [
  "mako-control-plane",
  "mako-data-plane",
  "mako-edge-gateway",
  "mako-telemetry-query",
];
const host = { instance: "127.0.0.1:9100", job: "public-beta-host" };
const file = { ...host, file: "/var/lib/mako-health/health.prom" };
const labels = (values) =>
  Object.entries(values)
    .map(([k, v]) => `${k}="${v}"`)
    .join(",");
const series = (name, values, tags = host) => ({ series: `${name}{${labels(tags)}}`, values });
const cases = [
  { name: "fresh health", age: "0+60x10", time: "5m" },
  { name: "collector stopped", age: "0x10", time: "5m", stale: file },
  { name: "health file missing", age: null, time: "2m", stale: { job: host.job, file: file.file } },
  { name: "exporter unreachable", age: "0+60x10", time: "2m", up: 0, stale: host },
  { name: "health file unreadable", age: "0+60x10", time: "2m", parseError: 1, stale: host },
  { name: "service unready", age: "0+60x10", time: "2m", unready: true },
  { name: "collector recovers", age: "0 0 0 0 0 0 360", time: "6m" },
];
const annotations = {
  summary: "Service health telemetry is missing, stale, or unreadable",
  runbook: "docs/dev-book.md#runbook-public-beta-operations-alerts",
};
const tests = cases.map((test) => ({
  name: test.name,
  interval: "1m",
  input_series: [
    series("up", `${test.up ?? 1}x10`),
    series("node_textfile_scrape_error", `${test.parseError ?? 0}x10`),
    ...(test.age === null ? [] : [series("node_textfile_mtime_seconds", test.age, file)]),
    ...services.flatMap((service) => [
      series("mako_service_active", "1x10", { ...host, service }),
      series(
        "mako_service_readiness",
        test.unready && service === "mako-data-plane" ? "0x10" : "1x10",
        { ...host, service },
      ),
    ]),
  ],
  alert_rule_test: [
    {
      eval_time: test.time,
      alertname: "MakoHealthCollectorStale",
      exp_alerts: test.stale
        ? [
            {
              exp_labels: { ...test.stale, severity: "critical", subsystem: "monitoring" },
              exp_annotations: annotations,
            },
          ]
        : [],
    },
    {
      eval_time: test.time,
      alertname: "MakoServiceUnavailable",
      exp_alerts: test.unready
        ? [
            {
              exp_labels: {
                service: "mako-data-plane",
                severity: "critical",
                subsystem: "service",
              },
              exp_annotations: {
                summary: "A Mako service is stopped or not ready",
                runbook: annotations.runbook,
              },
            },
          ]
        : [],
    },
  ],
  promql_expr_test: dashboards.map((dashboard) => ({
    expr: dashboard.panels[0].targets[0].expr,
    eval_time: test.time,
    exp_samples: test.stale
      ? []
      : services.map((service) => ({
          labels: `{service="${service}"}`,
          value: test.unready && service === "mako-data-plane" ? 1 : 2,
        })),
  })),
}));
writeFileSync(
  resolve(output, "health.test.json"),
  `${JSON.stringify({ rule_files: ["rules.yaml"], evaluation_interval: "1m", tests }, null, 2)}\n`,
);
console.log(`Prepared ${tests.length} health alert/dashboard cases in ${output}`);

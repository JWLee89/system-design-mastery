#!/usr/bin/env python3
"""Dashboards-as-code starter: python3 gen_dash.py > $M12/dashboards/shop-overview.json"""
import json

DS = {"type": "prometheus", "uid": "prom"}
_id = 0

def panel(title, kind, x, y, w, h, targets, unit="short", **extra):
    global _id; _id += 1
    p = {"id": _id, "title": title, "type": kind, "datasource": DS, "gridPos": {"x": x, "y": y, "w": w, "h": h},
         "targets": [{"refId": chr(65 + i), "datasource": DS, **t} for i, t in enumerate(targets)],
         "fieldConfig": {"defaults": {"unit": unit}, "overrides": []}}
    p.update(extra)
    return p

REQ = 'http_requests_total{job="shop", track=~"$track"}'
BKT = 'http_request_duration_seconds_bucket{job="shop", track=~"$track"}'
panels = [
    panel("Availability SLI, 5m (SLO 99.9%)", "stat", 0, 0, 6, 4,
          [{"expr": f'1 - sum(rate({REQ[:-1]},code="5xx"}}[5m])) / sum(rate({REQ}[5m]))'}], "percentunit",
          options={"reduceOptions": {"calcs": ["lastNotNull"]}},
          fieldConfig={"defaults": {"unit": "percentunit", "decimals": 3, "thresholds": {"mode": "absolute", "steps": [
              {"color": "red", "value": None}, {"color": "green", "value": 0.999}]}}, "overrides": []}),
    panel("Burn rate, 1h and 5m", "timeseries", 6, 0, 9, 4,
          [{"expr": f'(sum(rate({REQ[:-1]},code="5xx"}}[1h])) / sum(rate({REQ}[1h]))) / 0.001', "legendFormat": "1h"},
           {"expr": f'(sum(rate({REQ[:-1]},code="5xx"}}[5m])) / sum(rate({REQ}[5m]))) / 0.001', "legendFormat": "5m"}],
          "none", fieldConfig={"defaults": {"unit": "none", "custom": {"thresholdsStyle": {"mode": "line"}},
                               "thresholds": {"mode": "absolute", "steps": [{"color": "green", "value": None}, {"color": "red", "value": 14.4}]}},
                               "overrides": []}),
    panel("Traffic by route (req/s)", "timeseries", 15, 0, 9, 4,
          [{"expr": f"sum by (route) (rate({REQ}[1m]))", "legendFormat": "{{route}}"}], "reqps"),
    panel("Error ratio by route", "timeseries", 0, 4, 8, 7,
          [{"expr": f'sum by (route) (rate({REQ[:-1]},code="5xx"}}[1m])) / sum by (route) (rate({REQ}[1m]))', "legendFormat": "{{route}}"}],
          "percentunit"),
    panel("Latency p50/p90/p99 (aggregated buckets)", "timeseries", 8, 4, 8, 7,
          [{"expr": f"histogram_quantile({q}, sum by (le) (rate({BKT}[1m])))", "legendFormat": f"p{int(q * 100)}"}
           for q in (0.5, 0.9, 0.99)], "s",
          fieldConfig={"defaults": {"unit": "s", "custom": {"scaleDistribution": {"type": "log", "log": 10}}}, "overrides": []}),
    panel("Latency heatmap", "heatmap", 16, 4, 8, 7,
          [{"expr": f"sum by (le) (increase({BKT}[1m]))", "format": "heatmap", "legendFormat": "{{le}}"}], "s",
          options={"calculate": False, "yAxis": {"unit": "s"}, "cellGap": 1}),
    panel("Dependency outcomes (calls/s)", "timeseries", 0, 11, 8, 6,
          [{"expr": 'sum by (outcome) (rate(dependency_requests_total{job="shop"}[1m]))', "legendFormat": "{{outcome}}"}], "reqps"),
    panel("In flight (saturation)", "timeseries", 8, 11, 8, 6,
          [{"expr": 'sum by (track) (http_in_flight_requests{job="shop"})', "legendFormat": "{{track}}"}]),
    panel("Scrape health (up)", "stat", 16, 11, 8, 6, [{"expr": 'up{job="shop"}', "legendFormat": "{{track}}"}]),
]
dash = {
    "uid": "shop-overview", "title": "Shop: service overview", "schemaVersion": 39, "version": 1,
    "tags": ["m12", "generated"], "refresh": "10s", "time": {"from": "now-30m", "to": "now"},
    "templating": {"list": [{"name": "track", "type": "custom", "query": "stable,canary", "multi": True, "includeAll": True,
                             "allValue": ".*", "current": {"text": "All", "value": "$__all"}}]},
    "annotations": {"list": [{"name": "deploys", "datasource": DS, "enable": True, "iconColor": "blue",
                              "expr": 'max by (version) (build_info) unless max by (version) (build_info offset 5m)',
                              "titleFormat": "new version", "textFormat": "{{version}}"}]},
    "panels": panels,
}
print(json.dumps(dash, indent=2))

id := pm.UUID()
pm.Environment.Set("request_id", id)
pm.Request.Headers.Upsert("X-Request-Id", id)
fmt.Println("sending", pm.Request.Method)

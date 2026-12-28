pm.Test("status is 200", func(t *pm.T) {
	t.Equal(200, pm.Response.Code)
})
pm.Test("sent the id", func(t *pm.T) {
	t.Equal(pm.Environment.Get("request_id"), pm.Request.Headers.Get("x-request-id"))
})
pm.Test("token is t-9", func(t *pm.T) {
	t.Equal("t-9", pm.Response.Get("data.token"))
})
pm.Environment.Set("token", pm.Response.Get("data.token"))

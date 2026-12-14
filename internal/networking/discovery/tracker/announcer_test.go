package tracker

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestMalformedRedirectDoesNotExposeAnnounceURL(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Location", r.URL.Path+"%xx?"+r.URL.RawQuery)
		w.WriteHeader(http.StatusFound)
	}))
	defer server.Close()
	configured, err := parseProvider(server.URL + "/secret/announce?token=private")
	if err != nil {
		t.Fatal(err)
	}
	a := Announcer{httpClient: newHTTPClient()}
	_, err = a.httpAnnounce(t.Context(), configured, trackerRegistration{}, "")
	if err == nil || strings.Contains(err.Error(), "secret") || strings.Contains(err.Error(), "private") || strings.Contains(err.Error(), "info_hash") {
		t.Fatalf("malformed redirect should produce a sanitized error, got %v", err)
	}
}

func TestPrivateTrackerDisplay(t *testing.T) {
	urls := []string{"https://example.org:8080/secret/announce?token=private", "https://example.org:8080/other"}
	providers, err := parseProviders(urls)
	if err != nil {
		t.Fatal(err)
	}
	for i, want := range []string{"https://example.org:8080", "https://example.org:8080 #2"} {
		if providers[i].display != want || providers[i].announceURL.String() != urls[i] {
			t.Errorf("provider %d display or announce URL is incorrect", i)
		}
	}
}

func TestEffectiveAnnounceInterval(t *testing.T) {
	tests := []struct {
		name      string
		provider  time.Duration
		announces int
		expected  time.Duration
	}{
		{name: "initial", provider: 5 * time.Minute, announces: 2, expected: 5 * time.Second},
		{name: "minimum", provider: time.Second, announces: 3, expected: 5 * time.Second},
		{name: "provider", provider: 20 * time.Second, announces: 3, expected: 20 * time.Second},
		{name: "maximum", provider: 5 * time.Minute, announces: 3, expected: 30 * time.Second},
	}

	for _, test := range tests {
		if actual := effectiveAnnounceInterval(test.provider, test.announces); actual != test.expected {
			t.Errorf("%s: got %s, want %s", test.name, actual, test.expected)
		}
	}
}

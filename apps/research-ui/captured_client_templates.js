/* The generated client project's fixed files: the standard-library Go client,
 * its optional pinned transport and the project README. They hold no captured
 * value; captured_client.js adds the reviewed request and evidence beside them. */

// Fixed standard-library Go project; captured inputs remain shared JSON data.
function capturedClientGoFiles() {
  return {
    "go/go.mod":"module reb.local/observed\n\ngo 1.23.0\n",
    "go/client/mimic.go":String.raw`//go:build mimic

// Optional transport, pinned to github.com/saucesteals/mimic v1.0.2
// (946a948a9b5a4360847b7f7d4b1f2e63f64ddc9e), MIT.
// Enable only after the explicit dependency/review steps in README.md.
// This is a named compatibility candidate, not captured-browser equivalence.
package client

import (
    "context"
    "errors"
    "net"
    "net/http"
    "strings"
    "sync/atomic"
    "time"

    fhttp "github.com/saucesteals/fhttp"
    "github.com/saucesteals/mimic"
)

func init() { browserProfileSend=sendMimic }

func sendMimic(ctx context.Context,input Request,profile BrowserProfile) (*http.Response,func(),error) {
    if profile.Browser!="chrome" || profile.Version!="133.0.0.0" || profile.Platform!="linux" {
        return nil,nil,errors.New("unsupported browser profile")
    }
    deadline:=time.Duration(input.TimeoutMS)*time.Millisecond
    // fhttp's H2 stack can retry REFUSED_STREAM/GOAWAY. Single-use connections
    // plus one transport dial invocation refuse another stream/connection for this send.
    // Keep the transport fresh per operation; never share it or add a proxy.
    var dialed atomic.Bool
    base:=&fhttp.Transport{Proxy:nil,DisableKeepAlives:true,DisableCompression:true,
        ForceAttemptHTTP2:true,MaxResponseHeaderBytes:65536,TLSHandshakeTimeout:deadline,
        DialContext:func(ctx context.Context,network,address string)(net.Conn,error){
            if !dialed.CompareAndSwap(false,true) { return nil,errors.New("additional transport connection refused; review server state before another send") }
            return (&net.Dialer{}).DialContext(ctx,network,address)
        }}
    transport,err:=mimic.NewTransport(mimic.TransportOptions{Version:profile.Version,
        Brand:mimic.BrandChrome,Platform:mimic.PlatformLinux,Transport:base})
    if err!=nil { return nil,nil,err }
    cleanup:=transport.CloseIdleConnections
    if base.TLSNextProto["h2"]==nil { cleanup();return nil,nil,errors.New("pinned HTTP/2 profile initialization is unavailable") }
    request,err:=fhttp.NewRequestWithContext(ctx,input.Method,input.URL,strings.NewReader(*input.Body))
    if err!=nil { cleanup();return nil,nil,err }
    // Prevent body replay where the underlying transport checks GetBody. Empty
    // bodies are additionally protected by the single-dial-invocation/single-use boundary.
    request.GetBody=nil
    for _,pair:=range input.Headers { request.Header.Set(pair[0],pair[1]) }
    client:=&fhttp.Client{Transport:transport,Timeout:deadline,
        CheckRedirect:func(*fhttp.Request,[]*fhttp.Request)error{return fhttp.ErrUseLastResponse}}
    response,err:=client.Do(request)
    if err!=nil { cleanup();return nil,nil,err }
    standardRequest,err:=http.NewRequestWithContext(ctx,input.Method,input.URL,nil)
    if err!=nil { response.Body.Close();cleanup();return nil,nil,err }
    // TLS state types differ; do not invent a crypto/tls observation or cast it.
    return &http.Response{Status:response.Status,StatusCode:response.StatusCode,
        Proto:response.Proto,ProtoMajor:response.ProtoMajor,ProtoMinor:response.ProtoMinor,
        Header:http.Header(response.Header),Body:response.Body,ContentLength:response.ContentLength,
        Close:response.Close,Uncompressed:response.Uncompressed,Trailer:http.Header(response.Trailer),
        Request:standardRequest},cleanup,nil
}
`,
    "go/client/client.go":String.raw`// Package client sends only a complete, explicitly reviewed text request.
// It uses standard net/http HTTP/1.1, not the captured browser's TLS profile.
package client

import (
    "context"
    "crypto/tls"
    "encoding/json"
    "errors"
    "fmt"
    "io"
    "mime"
    "strconv"
    "net"
    "net/http"
    "net/url"
    "os"
    "regexp"
    "sort"
    "strings"
    "time"
    "unicode/utf8"
)

type Request struct {
    Method string ${'`'}json:"method"${'`'}
    URL string ${'`'}json:"url"${'`'}
    Headers HeaderPairs ${'`'}json:"headers"${'`'}
    Body *string ${'`'}json:"body"${'`'}
    TimeoutMS int ${'`'}json:"timeout_ms"${'`'}
}
// Header pairs reject JSON nulls rather than silently converting them to empty strings.
type HeaderPairs [][]string
func (headers *HeaderPairs) UnmarshalJSON(data []byte) error {
    if strings.TrimSpace(string(data)) == "null" { return errors.New("Header pairs cannot be null") }
    var pairs []json.RawMessage
    if err:=json.Unmarshal(data,&pairs);err!=nil { return err }
    if len(pairs)>64 { return errors.New("At most 64 header pairs are supported") }
    result:=make(HeaderPairs,0,len(pairs))
    for _,raw:=range pairs {
        var members []json.RawMessage
        if err:=json.Unmarshal(raw,&members);err!=nil { return err }
        if len(members)!=2 { return errors.New("Each header must contain exactly two strings") }
        pair:=make([]string,2)
        for i,member:=range members {
            value:=strings.TrimSpace(string(member))
            if len(value)<2 || value[0]!='"' { return errors.New("Header names and values must be strings, never null") }
            if err:=json.Unmarshal(member,&pair[i]);err!=nil { return err }
        }
        result=append(result,pair)
    }
    *headers=result
    return nil
}
type Config struct {
    ConfigVersion string ${'`'}json:"configVersion"${'`'}
    AllowedOrigin string ${'`'}json:"allowedOrigin"${'`'}
    Request *Request ${'`'}json:"request"${'`'}
    Transport *TransportConfig ${'`'}json:"transport"${'`'}
    TimeoutMS *int ${'`'}json:"timeoutMs"${'`'}
    RedirectPolicy *string ${'`'}json:"redirectPolicy"${'`'}
    CookiePolicy *string ${'`'}json:"cookiePolicy"${'`'}
    ResponseChecks *ResponseChecks ${'`'}json:"responseChecks"${'`'}
}
type TransportConfig struct {
    Mode string ${'`'}json:"mode"${'`'}
    BrowserProfile *BrowserProfile ${'`'}json:"browserProfile"${'`'}
}
type BrowserProfile struct {
    Browser string ${'`'}json:"browser"${'`'}
    Version string ${'`'}json:"version"${'`'}
    Platform string ${'`'}json:"platform"${'`'}
}
type ResponseChecks struct {
    Statuses []int ${'`'}json:"statuses"${'`'}
    ContentType *string ${'`'}json:"contentType"${'`'}
    JSONFields []JSONField ${'`'}json:"jsonFields"${'`'}
}
type JSONField struct {
    Pointer string ${'`'}json:"pointer"${'`'}
    Type string ${'`'}json:"type"${'`'}
    Equals json.RawMessage ${'`'}json:"equals,omitempty"${'`'}
}
type Validation struct {
    Configured bool ${'`'}json:"configured"${'`'}
    Passed bool ${'`'}json:"passed"${'`'}
}
type Policy struct {
    Transport TransportConfig ${'`'}json:"transport"${'`'}
    TimeoutMS int ${'`'}json:"timeoutMs"${'`'}
    RedirectPolicy string ${'`'}json:"redirectPolicy"${'`'}
    CookiePolicy string ${'`'}json:"cookiePolicy"${'`'}
    ResponseChecks ResponseChecks ${'`'}json:"responseChecks"${'`'}
}
type ClientError struct { Code string; Message string }
func (err *ClientError) Error() string { return err.Code+": "+err.Message }
func failure(code,message string) error { return &ClientError{Code:code,Message:message} }

func strictObject(data []byte, allowed, required []string) error {
    fields,err:=exactFields(data,allowed,required);if err!=nil { return err }
    for _,key:=range required { if string(fields[key])=="null" { return errors.New("Required configuration fields cannot be null") } }
    return nil
}
func (value *TransportConfig) UnmarshalJSON(data []byte) error {
    if err:=strictObject(data,[]string{"mode","browserProfile"},[]string{"mode"});err!=nil { return err }
    type plain TransportConfig;var parsed plain
    if err:=json.Unmarshal(data,&parsed);err!=nil { return err };*value=TransportConfig(parsed);return nil
}
func (value *BrowserProfile) UnmarshalJSON(data []byte) error {
    keys:=[]string{"browser","version","platform"}
    if err:=strictObject(data,keys,keys);err!=nil { return err }
    type plain BrowserProfile;var parsed plain
    if err:=json.Unmarshal(data,&parsed);err!=nil { return err };*value=BrowserProfile(parsed);return nil
}
func (value *ResponseChecks) UnmarshalJSON(data []byte) error {
    if err:=strictObject(data,[]string{"statuses","contentType","jsonFields"},nil);err!=nil { return err }
    type plain ResponseChecks;var parsed plain
    if err:=json.Unmarshal(data,&parsed);err!=nil { return err };*value=ResponseChecks(parsed);return nil
}
func (value *JSONField) UnmarshalJSON(data []byte) error {
    if err:=strictObject(data,[]string{"pointer","type","equals"},[]string{"pointer","type"});err!=nil { return err }
    type plain JSONField;var parsed plain
    if err:=json.Unmarshal(data,&parsed);err!=nil { return err };*value=JSONField(parsed);return nil
}

var mediaType = regexp.MustCompile("^[a-z0-9!#$&^_.+-]+/[a-z0-9!#$&^_.+-]+$")
var pointerEscape = regexp.MustCompile("~[^01]|~$")
var arrayIndex = regexp.MustCompile("^(0|[1-9][0-9]*)$")
var integerToken = regexp.MustCompile("^-?(0|[1-9][0-9]*)$")
// The optional build-tag adapter registers one audited profile implementation.
// Missing adapters are explicit errors, never a downgrade to standard HTTP.
var browserProfileSend func(context.Context,Request,BrowserProfile) (*http.Response,func(),error)
func configure(config Config,input Request) (Policy,error) {
    policy:=Policy{Transport:TransportConfig{Mode:"standard"},TimeoutMS:input.TimeoutMS,RedirectPolicy:"manual",CookiePolicy:"omit"}
    if config.ConfigVersion!="" && config.ConfigVersion!="reb-client-config-v1" { return policy,failure("invalid_config","Unsupported configVersion") }
    if config.Transport!=nil { policy.Transport=*config.Transport }
    if config.TimeoutMS!=nil { policy.TimeoutMS=*config.TimeoutMS }
    if config.RedirectPolicy!=nil { policy.RedirectPolicy=*config.RedirectPolicy }
    if config.CookiePolicy!=nil { policy.CookiePolicy=*config.CookiePolicy }
    if config.ResponseChecks!=nil { policy.ResponseChecks=*config.ResponseChecks }
    invalid:=func(message string)(Policy,error){return policy,failure("invalid_config",message)}
    if policy.TimeoutMS<100 || policy.TimeoutMS>30000 { return invalid("timeoutMs must be 100-30000 ms") }
    if policy.RedirectPolicy!="manual" && policy.RedirectPolicy!="error" { return invalid("redirectPolicy must be manual or error; redirects are never followed") }
    if policy.CookiePolicy!="omit" { return invalid("cookiePolicy must be omit; browser cookies are never acquired") }
    switch policy.Transport.Mode {
    case "standard":
        if policy.Transport.BrowserProfile!=nil { return policy,failure("unsupported_profile","Standard HTTP does not accept a browser profile") }
    case "browser-profile":
        profile:=policy.Transport.BrowserProfile
        if profile==nil || profile.Browser!="chrome" || profile.Version!="133.0.0.0" || profile.Platform!="linux" {
            return policy,failure("unsupported_profile","Only the pinned chrome 133.0.0.0 linux profile is supported; version/platform substitution is refused")
        }
        if browserProfileSend==nil { return policy,failure("unsupported_transport","Browser-profile transport requires the optional Go Mimic build; no fallback was attempted") }
    default: return policy,failure("unsupported_transport","Unknown transport mode; no browser execution or automatic fallback is implemented")
    }
    checks:=policy.ResponseChecks
    if len(checks.Statuses)>32 { return invalid("At most 32 accepted statuses are supported") }
    seen:=map[int]bool{}
    for _,status:=range checks.Statuses { if status<100 || status>599 || seen[status] { return invalid("statuses must contain distinct HTTP status integers") };seen[status]=true }
    if checks.ContentType!=nil && (len(*checks.ContentType)>128 || !mediaType.MatchString(*checks.ContentType)) { return invalid("contentType must be a lowercase media type without parameters") }
    if len(checks.JSONFields)>32 { return invalid("At most 32 JSON field checks are supported") }
    for _,field:=range checks.JSONFields {
        if len(field.Pointer)>1024 || field.Pointer!="" && !strings.HasPrefix(field.Pointer,"/") || pointerEscape.MatchString(field.Pointer) || len(strings.Split(field.Pointer,"/"))>33 {
            return invalid("Each JSON field requires a bounded RFC 6901 pointer")
        }
        if field.Type!="null" && field.Type!="boolean" && field.Type!="number" && field.Type!="string" && field.Type!="object" && field.Type!="array" { return invalid("Each JSON field requires an explicit supported type") }
        if field.Equals!=nil {
            var value any
            if err:=json.Unmarshal(field.Equals,&value);err!=nil { return invalid("Invalid equals value") }
            valid:=false
            switch value:=value.(type) {
            case nil: valid=field.Type=="null"
            case bool: valid=field.Type=="boolean"
            case string: valid=field.Type=="string" && len(value)<=2048
            case float64:
                token:=strings.TrimSpace(string(field.Equals));integer,err:=strconv.ParseInt(token,10,64)
                valid=field.Type=="number" && integerToken.MatchString(token) && err==nil && integer>=-9007199254740991 && integer<=9007199254740991 && value==float64(integer)
            }
            if !valid { return invalid("equals supports matching scalar types and safe integer numbers only") }
        }
    }
    return policy,nil
}
func ValidateResponse(result *Result,policy Policy) error {
    checks:=policy.ResponseChecks
    result.Validation=&Validation{Configured:len(checks.Statuses)>0 || checks.ContentType!=nil || len(checks.JSONFields)>0}
    if policy.RedirectPolicy=="error" && result.Status>=300 && result.Status<=399 { return failure("redirect_refused","Redirect response refused; no redirect was followed") }
    if len(checks.Statuses)>0 {
        matched:=false;for _,status:=range checks.Statuses { if status==result.Status { matched=true } }
        if !matched { return failure("response_status","Response status does not match the configured accepted statuses") }
    }
    if checks.ContentType!=nil {
        actual:="";count:=0;for _,header:=range result.Headers { if strings.EqualFold(header[0],"content-type") { count++;actual=strings.ToLower(strings.TrimSpace(strings.SplitN(header[1],";",2)[0])) } }
        if count!=1 || actual!=*checks.ContentType { return failure("response_content_type","Response Content-Type does not match the configured media type") }
    }
    if result.Validation.Configured && result.BodyTruncated { return failure("response_truncated","A bounded or incomplete response cannot pass configured response checks") }
    if len(checks.JSONFields)>0 {
        decoder:=json.NewDecoder(strings.NewReader(result.Body));decoder.UseNumber()
        if err:=unicodeJSON([]byte(result.Body));err!=nil { return failure("response_json","Response contains invalid Unicode escapes") }
        if result.BodyInvalidUTF8 { return failure("response_json","Response is not valid UTF-8 JSON") }
        if err:=uniqueJSON(decoder,0);err!=nil { return failure("response_json","Response is not complete valid JSON with unique keys") }
        if _,err:=decoder.Token();err!=io.EOF { return failure("response_json","Response contains trailing JSON data") }
        var body any
        decoder=json.NewDecoder(strings.NewReader(result.Body));decoder.UseNumber()
        if err:=decoder.Decode(&body);err!=nil { return failure("response_json","Response is malformed JSON") }
        for _,field:=range checks.JSONFields {
            value:=body
            if field.Pointer!="" {
                for _,part:=range strings.Split(field.Pointer[1:],"/") {
                    part=strings.ReplaceAll(strings.ReplaceAll(part,"~1","/"),"~0","~")
                    var found bool
                    switch container:=value.(type) {
                    case map[string]any: value,found=container[part]
                    case []any:
                        if arrayIndex.MatchString(part) { index,err:=strconv.Atoi(part);if err==nil && index<len(container) { value=container[index];found=true } }
                    }
                    if !found { return failure("response_field_missing","A configured JSON pointer is absent from the response") }
                }
            }
            kind:="null"
            switch value.(type) { case bool:kind="boolean";case string:kind="string";case json.Number:kind="number";case []any:kind="array";case map[string]any:kind="object" }
            if number,ok:=value.(json.Number);ok { if _,err:=number.Float64();err!=nil { return failure("response_field_type","Response number is outside the supported finite range") } }
            if kind!=field.Type { return failure("response_field_type","A configured JSON field has the wrong type") }
            if field.Equals!=nil {
                var expected any;if err:=json.Unmarshal(field.Equals,&expected);err!=nil { return failure("invalid_config","Invalid equals value") }
                actual:=value
                if number,ok:=value.(json.Number);ok {
                    if !integerToken.MatchString(number.String()) { return failure("response_field_value","Numeric equals requires an exact safe integer JSON token without fractions or exponent notation") }
                    converted,err:=number.Int64();if err!=nil || converted < -9007199254740991 || converted > 9007199254740991 { return failure("response_field_value","Response number cannot match a safe integer") };actual=float64(converted)
                }
                if actual!=expected { return failure("response_field_value","A configured JSON field has an unexpected value") }
            }
        }
    }
    result.Validation.Passed=result.Validation.Configured
    return nil
}

type Provenance struct {
    Format string ${'`'}json:"format"${'`'}
    Mode string ${'`'}json:"mode"${'`'}
    Problems []string ${'`'}json:"problems"${'`'}
}
type Result struct {
    DryRun bool ${'`'}json:"dry_run"${'`'}
    NetworkRequests *int ${'`'}json:"network_requests"${'`'}
    NetworkAttempted bool ${'`'}json:"network_attempted"${'`'}
    Ready bool ${'`'}json:"ready"${'`'}
    Problems []string ${'`'}json:"problems,omitempty"${'`'}
    Instruction string ${'`'}json:"instruction,omitempty"${'`'}
    Status int ${'`'}json:"status,omitempty"${'`'}
    URL string ${'`'}json:"url,omitempty"${'`'}
    RedirectFollowed bool ${'`'}json:"redirect_followed"${'`'}
    Headers [][]string ${'`'}json:"headers,omitempty"${'`'}
    Body string ${'`'}json:"body"${'`'}
    BodyTruncated bool ${'`'}json:"body_truncated"${'`'}
    BodyInvalidUTF8 bool ${'`'}json:"body_invalid_utf8,omitempty"${'`'}
    Validation *Validation ${'`'}json:"validation,omitempty"${'`'}
    Policy *Policy ${'`'}json:"policy,omitempty"${'`'}
}

// Reject duplicate keys before decoding: Go's usual last-value/merge behavior
// would disagree with the JavaScript client and could change a reviewed method.
func uniqueJSON(decoder *json.Decoder, depth int) error {
    if depth>64 { return errors.New("JSON nesting exceeds 64 levels") }
    value,err:=decoder.Token()
    if err!=nil { return err }
    delimiter,container:=value.(json.Delim)
    if !container { return nil }
    switch delimiter {
    case '{':
        seen:=map[string]bool{}
        for decoder.More() {
            key,err:=decoder.Token();if err!=nil { return err }
            name,ok:=key.(string);if !ok || seen[name] { return errors.New("Duplicate or malformed JSON object key") }
            seen[name]=true
            if err:=uniqueJSON(decoder,depth+1);err!=nil { return err }
        }
    case '[':
        for decoder.More() { if err:=uniqueJSON(decoder,depth+1);err!=nil { return err } }
    default: return errors.New("Unexpected JSON delimiter")
    }
    _,err=decoder.Token()
    return err
}
func exactFields(data []byte, allowed, required []string) (map[string]json.RawMessage,error) {
    var fields map[string]json.RawMessage
    if err:=json.Unmarshal(data,&fields);err!=nil { return nil,err }
    if fields==nil { return nil,errors.New("A JSON object is required") }
    permitted:=map[string]bool{};for _,key:=range allowed { permitted[key]=true }
    if allowed!=nil { for key:=range fields { if !permitted[key] { return nil,errors.New("Unknown or incorrectly cased request/configuration key") } } }
    for _,key:=range required { if _,ok:=fields[key];!ok { return nil,errors.New("A complete request object is required") } }
    return fields,nil
}
func (request *Request) UnmarshalJSON(data []byte) error {
    keys:=[]string{"method","url","headers","body","timeout_ms"}
    if _,err:=exactFields(data,keys,keys);err!=nil { return err }
    type plain Request
    var value plain
    if err:=json.Unmarshal(data,&value);err!=nil { return err }
    *request=Request(value)
    return nil
}
func (config *Config) UnmarshalJSON(data []byte) error {
    fields,err:=exactFields(data,[]string{"configVersion","allowedOrigin","request","transport","timeoutMs","redirectPolicy","cookiePolicy","responseChecks"},nil);if err!=nil { return err }
    if raw,ok:=fields["configVersion"];ok { var version string;if err:=json.Unmarshal(raw,&version);err!=nil || version!="reb-client-config-v1" { return errors.New("Unsupported configVersion") } }
    type plain Config
    var value plain
    if err:=json.Unmarshal(data,&value);err!=nil { return err }
    *config=Config(value)
    return nil
}
func (provenance *Provenance) UnmarshalJSON(data []byte) error {
    fields,err:=exactFields(data,nil,[]string{"format","mode","problems"});if err!=nil { return err }
    // Other provenance fields are extensible data, never case-folded aliases.
    if err:=json.Unmarshal(fields["format"],&provenance.Format);err!=nil { return err }
    if err:=json.Unmarshal(fields["mode"],&provenance.Mode);err!=nil { return err }
    return json.Unmarshal(fields["problems"],&provenance.Problems)
}

func unicodeJSON(data []byte) error {
    // A JSON escape starts at an unescaped backslash. Surrogates must pair.
    for i := 0; i < len(data); i++ {
        if data[i] != '\\' { continue }
        i++
        if i >= len(data) || data[i] != 'u' { continue }
        if i+4 >= len(data) { return errors.New("incomplete Unicode escape") }
        var code uint16
        if _, err := fmt.Sscanf(string(data[i+1:i+5]), "%04x", &code); err != nil { return err }
        i += 4
        if code >= 0xdc00 && code <= 0xdfff { return errors.New("unpaired Unicode surrogate") }
        if code < 0xd800 || code > 0xdbff { continue }
        if i+6 >= len(data) || data[i+1] != '\\' || data[i+2] != 'u' { return errors.New("unpaired Unicode surrogate") }
        var low uint16
        if _, err := fmt.Sscanf(string(data[i+3:i+7]), "%04x", &low); err != nil || low < 0xdc00 || low > 0xdfff { return errors.New("unpaired Unicode surrogate") }
        i += 6
    }
    return nil
}

// ReadJSON bounds local inputs and rejects invalid Unicode instead of accepting
// encoding/json's replacement characters. Unknown provenance fields are data.
func ReadJSON(path string, target any) error {
    file, err := os.Open(path)
    if err != nil { return err }
    defer file.Close()
    data, err := io.ReadAll(io.LimitReader(file, 1048577))
    if err != nil { return err }
    if len(data) > 1048576 || !utf8.Valid(data) { return errors.New("JSON exceeds 1 MiB or contains invalid UTF-8") }
    if err:=unicodeJSON(data);err!=nil { return err }
    decoder:=json.NewDecoder(strings.NewReader(string(data)));decoder.UseNumber()
    if err:=uniqueJSON(decoder,0);err!=nil { return err }
    if _,err:=decoder.Token();err!=io.EOF { return errors.New("Unexpected trailing JSON data") }
    return json.Unmarshal(data, target)
}

var token = regexp.MustCompile("^[!#$%&'*+.^_${'`'}|~0-9A-Za-z-]+$")
var method = regexp.MustCompile("^[A-Z][A-Z0-9!#$%&'*+.^_${'`'}|~-]{0,31}$")
var textMedia = regexp.MustCompile("^(text/[a-z0-9.+-]+|application/(json|[a-z0-9.-]+\\+json|xml|[a-z0-9.-]+\\+xml|x-www-form-urlencoded|graphql|x-ndjson|ndjson))$")
// Headers net/http computes; every other captured header is sent as captured.
var framing = map[string]bool{
    "host":true, "content-length":true, "connection":true, "transfer-encoding":true,
    "keep-alive":true, "proxy-connection":true, "te":true, "trailer":true, "upgrade":true,
}
func printableASCII(value string) bool {
    for _, character := range value { if character < 32 || character > 126 { return false } }
    return true
}
func forbiddenMethod(value string) bool { return value == "CONNECT" || value == "TRACE" || value == "TRACK" }
func requestURL(value string) (*url.URL, error) {
    parsed, err := url.Parse(value)
    if err != nil || len(value)>8192 || !printableASCII(value) || strings.ContainsAny(value," \\#") ||
        !(strings.HasPrefix(value,"http://") || strings.HasPrefix(value,"https://")) ||
        parsed.Hostname()=="" || parsed.User!=nil || parsed.Opaque!="" || strings.Contains(parsed.Host,"%") {
        return nil, errors.New("Go requires a complete ASCII HTTP(S) URL without credentials, fragment, whitespace or escapes in its host; original evidence is unchanged")
    }
    return parsed,nil
}
func origin(parsed *url.URL) string {
    host, port := strings.ToLower(parsed.Hostname()),parsed.Port()
    if port == "80" && parsed.Scheme == "http" || port == "443" && parsed.Scheme == "https" { port = "" }
    if port != "" { host = net.JoinHostPort(host,port) } else if strings.Contains(host,":") { host = "["+host+"]" }
    return parsed.Scheme+"://"+host
}
func Issues(input Request) []string {
    problems := []string{}
    if !method.MatchString(input.Method) || forbiddenMethod(input.Method) { problems=append(problems,"Unsupported uppercase HTTP method") }
    if _,err:=requestURL(input.URL);err!=nil { problems=append(problems,err.Error()) }
    if input.Headers==nil || len(input.Headers)>64 { problems=append(problems,"At most 64 complete header pairs are required") }
    seen:=map[string]bool{}
    for _,pair:=range input.Headers {
        if len(pair)!=2 { problems=append(problems,"Malformed header pair");continue }
        name,value:=pair[0],pair[1];lower:=strings.ToLower(name)
        if !token.MatchString(name) || len(name)>128 || len(value)>65536 || !printableASCII(value) || strings.TrimSpace(value)!=value { problems=append(problems,"Go supports only bounded ASCII header values without surrounding whitespace or controls") }
        if seen[lower] { problems=append(problems,"Duplicate header names are unsupported") };seen[lower]=true
        if framing[lower] { problems=append(problems,"Framing and connection headers are computed by net/http; remove them from the reviewed request") }
        if lower=="content-encoding" { problems=append(problems,"Encoded request bodies require manual reconstruction from original bytes") }
        if lower=="x-http-method" || lower=="x-http-method-override" || lower=="x-method-override" {
            for _,part:=range strings.Split(value,",") { if forbiddenMethod(strings.ToUpper(strings.TrimSpace(part))) { problems=append(problems,"Unsupported method override") } }
        }
        if lower=="content-type" {
            media,params,err:=mime.ParseMediaType(value)
            if err!=nil || !textMedia.MatchString(media) { problems=append(problems,"Only complete recognized text media types are supported") }
            charset:=strings.ToLower(params["charset"])
            if charset!="" && charset!="utf-8" && charset!="utf8" { problems=append(problems,"Only UTF-8 request bodies are supported") }
        }
    }
    if input.Body==nil || !utf8.ValidString(*input.Body) || len(*input.Body)>65536 { problems=append(problems,"Complete UTF-8 body of at most 64 KiB is required") }
    if (input.Method=="GET" || input.Method=="HEAD") && input.Body!=nil && *input.Body!="" { problems=append(problems,"GET/HEAD bodies are unsupported") }
    if input.TimeoutMS<100 || input.TimeoutMS>30000 { problems=append(problems,"Timeout must be 100-30000 ms") }
    return problems
}

// Send performs no network access unless send is true and all review gates pass.
func Send(ctx context.Context, input Request, config Config, provenance Provenance, send bool) (Result,error) {
    if config.Request!=nil { input=*config.Request }
    problems:=Issues(input)
    policy,configurationError:=configure(config,input)
    if configurationError!=nil { problems=append(problems,configurationError.Error()) }
    if config.Request==nil && (provenance.Format!="reb-client-project-v1" || provenance.Mode!="raw" || len(provenance.Problems)>0) {
        problems=append(problems,"Provide a complete reviewed config.request for redacted, unknown or unsupported evidence")
    }
    zero,one:=0,1
    result:=Result{DryRun:!send,NetworkRequests:&zero,Ready:len(problems)==0,Problems:problems,Policy:&policy,Instruction:"Review evidence/config.json, set allowedOrigin, then explicitly run with --send"}
    if !send { return result,nil }
    if configurationError!=nil { return result,configurationError }
    if len(problems)>0 { return result,failure("invalid_input",strings.Join(problems,"; ")) }
    parsed,_:=requestURL(input.URL)
    if config.AllowedOrigin!=origin(parsed) { return result,failure("wrong_origin","config.allowedOrigin must exactly match the reviewed request origin") }
    if err:=ctx.Err();err!=nil { return result,failure("canceled",err.Error()) }
    input.TimeoutMS=policy.TimeoutMS
    request,err:=http.NewRequestWithContext(ctx,input.Method,input.URL,strings.NewReader(*input.Body))
    if err!=nil { return result,err }
    for _,pair:=range input.Headers { request.Header.Set(pair[0],pair[1]) }
    // A fresh HTTP/1.1 transport avoids pooled-connection replay and ambient
    // proxies/cookies. TLS verification stays enabled. Header order/casing and
    // framing remain net/http's, not captured wire evidence.
    transport:=&http.Transport{DisableKeepAlives:true,DisableCompression:true,MaxResponseHeaderBytes:65536,
        TLSNextProto:map[string]func(string,*tls.Conn)http.RoundTripper{}}
    defer transport.CloseIdleConnections()
    client:=&http.Client{Transport:transport,Timeout:time.Duration(input.TimeoutMS)*time.Millisecond,
        CheckRedirect:func(*http.Request,[]*http.Request)error{return http.ErrUseLastResponse}}
    // Errors before receiving a response cannot prove whether the server saw it.
    result.NetworkAttempted=true
    result.Instruction="The server may have processed this request; check its state before deciding whether another send is safe. No application retry or fallback was requested."
    result.NetworkRequests=nil
    var response *http.Response
    if policy.Transport.Mode=="browser-profile" {
        var cleanup func()
        response,cleanup,err=browserProfileSend(ctx,input,*policy.Transport.BrowserProfile)
        if cleanup!=nil { defer cleanup() }
    } else { response,err=client.Do(request) }
    if err!=nil {
        code:="network";var networkError net.Error
        if errors.Is(err,context.Canceled) { code="canceled" } else if errors.As(err,&networkError) && networkError.Timeout() || errors.Is(err,context.DeadlineExceeded) { code="timeout" }
        return result,failure(code,"Transport failed; the server outcome may be unknown")
    }
    result.NetworkRequests=&one
    result.Status=response.StatusCode
    result.URL=response.Request.URL.String()
    defer response.Body.Close()
    headers:=[][]string{};names:=make([]string,0,len(response.Header))
    for name:=range response.Header { names=append(names,name) };sort.Strings(names)
    for _,name:=range names { for _,value:=range response.Header[name] { headers=append(headers,[]string{name,value}) } }
    result.Headers=headers
    body,err:=io.ReadAll(io.LimitReader(response.Body,65537))
    if err!=nil {
        if len(body)>65536 { body=body[:65536] }
        result.Body=strings.ToValidUTF8(string(body),"\ufffd")
        result.BodyTruncated=true
        code:="response_read";var networkError net.Error
        if errors.Is(err,context.Canceled) { code="canceled" } else if errors.As(err,&networkError) && networkError.Timeout() { code="timeout" }
        return result,failure(code,"Response body could not be read completely")
    }
    truncated:=len(body)>65536;if truncated { body=body[:65536] }
    result=Result{Ready:true,NetworkAttempted:true,NetworkRequests:&one,Policy:&policy,Instruction:result.Instruction,Status:response.StatusCode,URL:response.Request.URL.String(),
        Headers:headers,Body:strings.ToValidUTF8(string(body),"\ufffd"),BodyTruncated:truncated,BodyInvalidUTF8:!utf8.Valid(body)}
    validationError:=ValidateResponse(&result,policy)
    return result,validationError
}
`,
    "go/services/service001.go":String.raw`// Package services contains only the one observed operation; names imply no API schema.
package services

import (
    "context"
    "errors"
    "os"
    "path/filepath"
    "reb.local/observed/client"
)

func Request001(ctx context.Context, root string, send bool) (client.Result,error) {
    var input client.Request
    var provenance client.Provenance
    var config client.Config
    if err:=client.ReadJSON(filepath.Join(root,"requests","request-001.json"),&input);err!=nil { return client.Result{},err }
    if err:=client.ReadJSON(filepath.Join(root,"provenance.json"),&provenance);err!=nil { return client.Result{},err }
    if err:=client.ReadJSON(filepath.Join(root,"config.json"),&config);err!=nil && !errors.Is(err,os.ErrNotExist) { return client.Result{},err }
    return client.Send(ctx,input,config,provenance,send)
}
`,
    "go/cmd/request-001/main.go":String.raw`package main

import (
    "context"
    "encoding/json"
    "fmt"
    "os"
    "reb.local/observed/services"
)

func main() {
    send:=false
    if len(os.Args)==2 && os.Args[1]=="--send" { send=true } else if len(os.Args)!=1 {
        fmt.Fprintln(os.Stderr,"Usage: from go/, go run ./cmd/request-001 [--send]");os.Exit(2)
    }
    result,err:=services.Request001(context.Background(),"..",send)
    if err!=nil {
        fmt.Fprintln(os.Stderr,err)
        if result.NetworkAttempted { fmt.Fprintln(os.Stderr,result.Instruction) }
        os.Exit(1)
    }
    encoder:=json.NewEncoder(os.Stdout);encoder.SetIndent("","  ")
    if err:=encoder.Encode(result);err!=nil { fmt.Fprintln(os.Stderr,err);os.Exit(1) }
}
`,
  };
}

function capturedClientReadme(mode) {
  return String.raw`# One observed API operation

This project contains one reviewed request representation, not a discovered API specification or SDK. Neutral service/operation names imply no business schema. Captured inputs and evidence are data, never executable source.

## Start with Go

Use Go 1.23+ for the dependency-free standard transport. From go/, run:

    go run ./cmd/request-001

This is a dry run and sends nothing. Review the shared root request, provenance and evidence. Copy config.example.json to config.json and set allowedOrigin to the exact authorized origin. Only an explicit send performs a request:

    go run ./cmd/request-001 --send

Run from go/ so shared JSON paths resolve to the parent folder. For redacted or unsupported exports, supply a complete reviewed config.request with method, url, headers (pairs), body and timeout_ms. Evidence files remain unchanged. Captured Authorization, Cookie and other headers are sent exactly as reviewed; the client keeps no cookie jar and adds no ambient credentials or proxy. Mutating methods can change server state.

## Shared configuration and response checks

configVersion is reb-client-config-v1. An omitted version supports older local configs; a different version is rejected. Unknown keys and duplicate JSON keys are rejected. Request/config numeric tokens must be exact safe integers, without exponent or fractional notation.

- transport: {"mode":"standard","browserProfile":null} works in both clients. Optional browser-profile is Go-only; see below.
- timeoutMs: null inherits the request timeout; an integer 100–30000 overrides it for the entire send, including response reading.
- redirectPolicy: manual returns the first response; error returns redirect_refused for 3xx. Neither follows any redirect.
- cookiePolicy: omit is the only supported value. No browser cookies, cookie jar or saved login is acquired.
- responseChecks: opt-in accepted statuses, media type and explicit JSON pointer checks. No schema is inferred from one capture.

For an authored stock fixture, replace responseChecks with:

    {
      "statuses": [200],
      "contentType": "application/json",
      "jsonFields": [
        {"pointer":"/availability","type":"string","equals":"in_stock"},
        {"pointer":"/quantity","type":"number","equals":4}
      ]
    }

A missing quantity never becomes zero. Null, missing, wrong type and wrong value stay distinct. Empty statuses/jsonFields and null contentType disable their respective checks. With no checks, validation.configured and validation.passed are both false: an HTTP 200 is not proof of a valid business result. Choose checks for your actual operation; the example intentionally accepts only in-stock quantity four.

JSON pointers use RFC 6901: empty pointer selects the root, ~1 means slash and ~0 means tilde; array indexes are canonical nonnegative integers. Types are null, boolean, number, string, object and array. equals accepts matching string/boolean/null or safe-integer values only. Numeric response equality requires a bare integer JSON token, without fractions or exponents, to avoid rounded or underflowed matches. Duplicate keys, invalid UTF-8/Unicode, malformed JSON and nesting deeper than 64 fail JSON checks. At most 32 status values and 32 JSON fields are accepted. MIME checks compare one media type case-insensitively, ignoring parameters; repeated Content-Type fields fail.

Errors have distinct codes: invalid_input, invalid_config, unsupported_transport, unsupported_profile, wrong_origin, network, timeout (and canceled in Go), response_read, redirect_refused, response_status, response_content_type, response_truncated, response_json, response_field_missing, response_field_type and response_field_value. Go returns *client.ClientError with the partial Result; JavaScript errors expose code and result. Input file parsing can also fail before Send. After a network error the server outcome can be unknown; inspect its state before another deliberate send. No tool automatically falls back or resends. A response body is limited to 64 KiB; configured checks never pass a truncated body. Partial-response failures preserve known status, URL, headers and bounded body.

## Optional pinned Go browser-profile transport (experimental)

The optional go/client/mimic.go adapter uses exactly github.com/saucesteals/mimic v1.0.2, source commit 946a948a9b5a4360847b7f7d4b1f2e63f64ddc9e. It is experimental, source-only and excluded from ordinary builds. Standard Go and JavaScript clients remain available without this dependency.

Before setup: fhttp v1.0.1's applicable license grant and notice chain remain unresolved. Its pinned repository has no LICENSE/COPYING/NOTICE file; Go-derived headers do not establish permissions for all fork changes. See the [upstream license issue](https://github.com/useflyent/fhttp/issues/19). Resolve applicable permissions and notice obligations before enabling or distributing this optional dependency. The export contains no third-party source or binary.

After resolving those requirements, with Go 1.24+ already installed, run from go/:

    GOTOOLCHAIN=local go get github.com/saucesteals/mimic@946a948a9b5a4360847b7f7d4b1f2e63f64ddc9e
    GOTOOLCHAIN=local go build -tags mimic ./...
    GOTOOLCHAIN=local go vet -tags mimic ./...

Review and retain the resulting go.mod and go.sum. Do not use an unpinned/latest Mimic version: later API generations differ. The standard project contains no downloaded dependency or binary. Mimic is MIT; its pinned dependencies include fhttp v1.0.1 and uTLS v1.7.4-0.20250519154908-0557f61cb0b8.

Select exactly:

    "transport": {
      "mode": "browser-profile",
      "browserProfile": {
        "browser": "chrome",
        "version": "133.0.0.0",
        "platform": "linux"
      }
    }

Then dry-run with go run -tags mimic ./cmd/request-001; append --send only after authorization/review. Other browser/version/platform combinations fail before I/O. The version is a named Chromium-133 compatibility target, not a claim that the capture used this build. This upstream pin maps versions >=133 to the same HelloChrome_133; REB refuses newer labels rather than implying corresponding newer handshakes. User-Agent and low-entropy Client Hints come from the same allowlisted profile, never copied credential-bearing/browser-controlled headers.

The adapter configures direct HTTP/HTTP2/TLS, verified certificates, no proxy/jar, no decompression and stopped redirects. Each deliberate operation has a fresh single-use transport and permits one transport dial invocation, blocking retry connections; upstream's internal HTTP2 retry paths are not application-level permission to resend.

The repository's explicit --mimic validation lane builds/tests/vets the tagged module and checks authored HTTP plus certificate rejection. Its owned HTTPS fixtures require ALPN HTTP/1.1 and HTTP/2 success for GET, empty POST and text-body POST, using an ephemeral CA only in an isolated test subprocess without disabling certificate verification. H2 fault cases inject REFUSED_STREAM or GOAWAY(last-stream=0) after the complete request body and END_STREAM, then count every connection/request stream; unguarded empty-POST controls must demonstrate a second complete request. Treat these bounded runtime checks as unverified until the lane passes at the exact revision under review. Other fault timings and browser equivalence remain separate gates. The repository writes verbose test output and a scoped package/test dependency receipt under build/client-project-qa; this export does not contain a passing acceptance receipt.

No perfect browser fingerprint is promised. Header order is upstream-generated, not recovered wire evidence; TLS randomness, session/resumption, HTTP2, Client Hints policy, JavaScript/browser state and route can differ. JA3 alone cannot establish equivalence. HTTP3/QUIC and standalone real-browser execution/fallback are unsupported. JavaScript rejects browser-profile selection without a silent downgrade.

Source: https://github.com/saucesteals/mimic/tree/946a948a9b5a4360847b7f7d4b1f2e63f64ddc9e

## JavaScript

Use Node.js 22+; no packages or installation are needed. Run node examples/request-001.mjs for dry-run, or append --send after the same review. The direct built-in Node HTTP(S) transport does not use Fetch dispatchers or ambient proxy variables, does not decompress responses, and explicitly keeps TLS certificate verification enabled. It sends one request with no redirects/cookies. It is not a browser or its TLS/HTTP2 profile.

## Layout

- go/go.mod: dependency-free default module; explicit optional setup records pinned dependencies here
- go/client/client.go: standard HTTP/1.1 client, shared configuration and response validation
- go/client/mimic.go: optional build-tag profile adapter
- go/services/service001.go and go/cmd/request-001/main.go: one operation and dry-run/send CLI
- src/client.mjs and src/services/service-001.mjs: standard Node transport and one operation
- examples/request-001.mjs: explicit JavaScript dry-run/send CLI
- requests/request-001.json: reviewed request data
- config.example.json: shared policy/check placeholders; local config.json is ignored
- provenance.json: exact source references, unresolved problems and limitations
- evidence/: retained raw evidence or an explicitly labeled best-effort redacted copy

## Fidelity and privacy

Export mode: ${mode}. Raw capture/run evidence remains unchanged even when it cannot be replayed. Retained CDP strings/base64 are not original HTTP wire bytes. Duplicate wire headers, casing/order, framing, extra-info headers and state may be absent. Binary, multipart, encoded or truncated requests remain evidence-only until deliberately reconstructed. No automatic credential extraction occurs. Go's standard lane requires ASCII URLs/headers; Unicode originals remain evidence. TypeScript and Python generators are not included.

Raw values stay raw in this explicit export and can include credentials/personal data. Redacted copies remove header values and bodies and strip URL credentials/query/fragment; names, paths, identifiers and arbitrary secrets can remain. This best-effort export never rewrites local evidence. Review before sharing. .gitignore excludes config, request data, evidence and provenance; it is not a security boundary.
`;
}

// CommonJS entry point for captured_client.js in the offline exporter.
if (typeof module === 'object' && module?.exports && typeof require === 'function') module.exports = {capturedClientGoFiles,capturedClientReadme};

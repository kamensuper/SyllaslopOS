//! Pages built into Wander, so it is useful with no network at all.

pub const HOME: &[u8] = br##"<html><head><title>Wander - Start</title>
<style>
body { background: #f6f3ec; color: #22222a; }
h1 { color: #2a4f86; margin-bottom: 4px; }
.tag { color: #7a6f60; }
.card { background: #ffffff; border: 1px solid #d8d0c0; padding: 8px; margin: 10px 0 10px 0; }
.card h2 { color: #8a3b12; margin-top: 0; }
.dim { color: #888; font-size: 12px; }
</style></head>
<body>
<h1>Wander</h1>
<p class="tag">The web browser of SyllaslopOS. Small, honest, and offline-friendly.</p>
<div class="card">
<h2>Go somewhere</h2>
<ul>
<li><a href="http://frogfind.com/">FrogFind</a> - search the web, simplified for small browsers</li>
<li><a href="http://68k.news/">68k.news</a> - headlines as plain HTML</li>
<li><a href="http://info.cern.ch/hypertext/WWW/TheProject.html">The first website</a> (CERN, 1991)</li>
<li><a href="http://example.com/">example.com</a></li>
<li><a href="about:test">The engine test page</a></li>
<li><a href="about:help">How Wander works</a></li>
</ul>
</div>
<div class="card">
<h2>This page is alive</h2>
<script>
var greeting = 'Hello from JavaScript';
var squares = '';
for (var i = 1; i <= 8; i++) { squares += i * i; if (i < 8) { squares += ', '; } }
document.write('<p><b>' + greeting + '!</b> The first squares are ' + squares + '.</p>');
document.write('<p class="dim">' + navigator.userAgent + '</p>');
</script>
<noscript><p>Scripts are off.</p></noscript>
</div>
<p class="dim">Wander speaks HTTP/1.0. Secure (https) sites need TLS, which it does not have yet; FrogFind can fetch them for you.</p>
</body></html>"##;

pub const HELP: &[u8] = br##"<html><head><title>How Wander works</title></head><body>
<h1>How Wander works</h1>
<h2>Network</h2>
<p>SyllaslopOS drives an Intel e1000 network card (QEMU's default, <code>-nic user,model=e1000</code>).
It gets an address over DHCP, resolves names with DNS, and talks HTTP/1.0 over its own TCP.</p>
<h2>HTML and CSS</h2>
<p>Pages are read in one pass. Headings, paragraphs, lists, links, <code>pre</code>, block quotes,
rules, simple tables and forms are drawn. CSS supports tag, class and id selectors and
colors, backgrounds, font size and weight, alignment, underline, margins, padding, borders and
<code>display: none</code>.</p>
<h2>JavaScript</h2>
<p>An insanely small interpreter: integers, strings, variables, <code>if</code>, loops and
<code>document.write</code>. There are no functions, objects or DOM queries.</p>
<h2>Keys</h2>
<ul><li><b>Tab</b> or click the address bar to type a URL, <b>Enter</b> to go</li>
<li><b>Up/Down</b>, <b>Page Up/Down</b>, <b>Home/End</b> scroll</li>
<li><b>Backspace</b> (outside the address bar) goes back</li></ul>
<p><a href="about:home">Back to the start page</a></p>
</body></html>"##;

pub const TEST: &[u8] = br##"<html><head><title>Engine test</title>
<style>
.box { background: #e8f0ff; border: 1px solid #5070c0; padding: 6px; }
#warn { color: #c00000; font-weight: bold; }
.center { text-align: center; }
.hidden { display: none; }
</style></head><body>
<h1>Engine test</h1>
<h2>Text</h2>
<p>Plain, <b>bold</b>, <u>underlined</u>, <small>small</small>, <code>code</code>, and an
entity test: &lt;tag&gt; &amp; &quot;quotes&quot; &#65;&#x42;C.</p>
<p id="warn">This line is red and bold by id.</p>
<p class="center">This line is centred by class.</p>
<p class="hidden">You should never see this.</p>
<div class="box">A box with a background, border and padding. It wraps its text across
several lines when the window is narrow enough to need it.</div>
<h2>Lists</h2>
<ol><li>First</li><li>Second</li><li>Third</li></ol>
<ul><li>Apples<li>Pears<li>Plums</ul>
<h2>Preformatted</h2>
<pre>  fn main() {
      println!("spaces kept");
  }</pre>
<blockquote>A quotation, indented and grey.</blockquote>
<hr>
<h2>Script</h2>
<script>
var a = 17, b = 5;
document.write('<p>' + a + ' / ' + b + ' = ' + (a / b) + ' remainder ' + (a % b) + '</p>');
if (a > b) { document.write('<p>Comparison works.</p>'); }
document.title = 'Engine test (scripted title)';
</script>
<table><tr><th>Name</th><th>Size</th></tr><tr><td>kernel</td><td>1.2 MB</td></tr></table>
<p>Form: <input type="text" value="search"> <input type="submit" value="Go"></p>
<p><a href="about:home">Home</a></p>
</body></html>"##;

/// The built-in page for an `about:` URL.
pub fn about(url: &[u8]) -> Option<&'static [u8]> {
    match url {
        b"about:home" | b"about:blank" | b"about:" => Some(HOME),
        b"about:help" => Some(HELP),
        b"about:test" => Some(TEST),
        _ => None,
    }
}

/// An error page: `heading`, then `detail`, then the URL that failed.
pub fn error(out: &mut [u8], heading: &[u8], detail: &[u8], url: &[u8]) -> usize {
    let parts: [&[u8]; 9] = [
        b"<html><head><title>Problem loading page</title><style>body{background:#fbf7f0} h1{color:#8a3b12}</style></head><body><h1>",
        heading,
        b"</h1><p>",
        detail,
        b"</p><p><small>",
        url,
        b"</small></p><p><a href=\"about:home\">Start page</a> | <a href=\"http://frogfind.com/\">FrogFind</a></p></body></html>",
        b"",
        b"",
    ];
    let mut n = 0;
    for p in parts {
        for &b in p {
            if n < out.len() {
                out[n] = if b == b'<' && core::ptr::eq(p, url) { b'?' } else { b };
                n += 1;
            }
        }
    }
    n
}

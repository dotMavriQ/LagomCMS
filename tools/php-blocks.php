<?php
// Reference output: LagomCMS 2's own parser over a content folder, as one JSON object
// {"collection/slug": blocks}. Used by `lagom check-blocks` to prove parity.
// Usage: php tools/php-blocks.php <path to LagomCMS2> <content dir>
declare(strict_types=1);
[$self, $lagom2, $content] = $argv + [null, null, null];
require $lagom2 . '/vendor/autoload.php';
$parser = new Lagom\Content\Blocks();
$out = [];
foreach (glob($content . '/*/*/index.md') as $path) {
    $rel = substr(dirname($path), strlen($content) + 1);
    [$yaml, $body] = Lagom\Content\FrontMatter::split((string) file_get_contents($path));
    $out[$rel] = $parser->parse($body);
}
ksort($out);
echo json_encode($out, JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES);

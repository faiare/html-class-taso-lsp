@php $html = '<p class="no">'; @endphp
{{-- <p class="no"> --}}
<html class="«root»">
{{ '<p class="no">' }} {!! '<p class="no">' !!}
@if ($a < $b && $c === '<p class="no">') <p class="«shown»"></p> @endif
<p class="«base {{ $on ? "«on»" : '«off»' }} btn-{{ $size ?: 'no' }} @if($x === "no") conditional @else other @endif end»"></p>
<p @class(['«p-4»', '«font-bold text-sm»' => $isActive, $x => 'no', $on ? '«a»' : '«b»'])></p>
<p @class([
    '«one»',
    'no-' . $size,
    '«two »three-' . $size => true,
]) @if($a > 1) class="«after»" @endif @click="no"></p>
<p class="«{{ ['a' => '«text-a»', 'b' => '«text-b»'][$type] ?? '«text-c»' }}»"></p>
<p class="«{{ match ($type) { 'no', 'nope' => '«m-1»', default => "«m-2 $x»" } }}»"></p>
<p class="«{{ $attributes->get('no') }} @container @md:flex»"></p>
<x-button class="«component»" :value="$no" mail="a@if.example"/>
<script>const a = {{ $json }}; const b = cn("«a {{ "x" }} b»", @json($x)); // it's</script>
<p class="«last»"></p>

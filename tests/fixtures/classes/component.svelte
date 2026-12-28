<script lang="ts">
  let all = clsx('«from script»');
  const html = '<p class="no">';
</script>

<!-- <p class="no"> -->
<p class="«static {active ? '«on»' : "«off»"} btn-{size === 'no' ? 'no' : 'no« a»'} end»">{cn('«shown»')} {'no'}</p>
<p class={active && '«solo»'} {...rest} {id}></p>
<p class={['«one»', big && '«two»', { ‹three›: x, '«four five»': y }]}></p>
<p class:‹active›={on} class:‹w-full› class:‹wide›></p>
<p class=‹btn-{size}›></p>
{#if kind === '<p class="no">'}
  <p class='«inside»' on:click={() => cn('«clicked»')} title="{'no'} class='no'"></p>
{:else if x}
  <Title class="«component»">{@html '<p class="no">'}</Title>
{/if}
{#each items as item (item.id)}<p class="«item»"></p>{/each}
<style>.a { content: '<p class="no">' }</style>

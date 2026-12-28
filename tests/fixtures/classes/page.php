<?php
$html = '<p class="no">'; // ?><p class="«after a comment»"><?php
$html = "<p class='no'> ?> {$a['no']}";
/* ?> <p class="no"> */
$html = <<<HTML
  <p class="no"> ?>
  HTMLS
  HTML;
#[Attribute('?>')]
if ($a): ?>
<div class="«box <?= $on ? '«on»' : "«off»" ?> col-<?php echo $n ?> <?php if ($a > "b") { ?>raw<?php } ?>»">
<p <?= 'class="no"' ?> class='«single <?php echo '«echoed»'; echo 'unread'; ?>»'></p>
<p class=<?= $a ?>></p>
<script>var s = "<?= '</script>' ?>"; cn('«script»');</script>
<?php endif; echo '<p class="no">';

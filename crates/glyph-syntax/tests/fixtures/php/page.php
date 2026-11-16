<html>
<body>
<?php function title(string $name): string { return "Hi $name"; } ?>
<h1><?= title("you") ?></h1>
<script>
  function greet(who) {
    return "hello " + who;
  }
</script>
<?php if ($x): ?>
<p class="note">Shown</p>
<?php endif; ?>
</body>
</html>

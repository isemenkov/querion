<script setup lang="ts">
import { computed, ref } from 'vue'

interface Props {
  label: string
}

const props = defineProps<Props>()
const count = ref<number>(0)
const doubled = computed(() => count.value * 2)

function bump(step: number): void {
  count.value += step
}
</script>

<template>
  <button type="button" @click="bump(1)">{{ props.label }}: {{ doubled }}</button>
</template>

<style>
button { color: rebeccapurple; }
</style>

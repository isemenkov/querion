<template>
  <div class="cart" :class="{ empty: !items.length }">
    <!-- Lines -->
    <cart-line
      v-for="(item, index) in items"
      :key="item.id"
      :item="item"
      @remove="drop(index)"
    />
    <p v-if="total > 0">{{ total.toFixed(2) }} UAH</p>
    <template #footer="{ close }">
      <button @click.prevent="close">Close</button>
    </template>
  </div>
</template>

<script type="text/ecmascript-6">
import CartLine from './CartLine.vue';

export default {
  name: 'Cart',
  components: { CartLine },
  props: {
    items: { type: Array, required: true },
  },
  computed: {
    total() {
      return this.items.reduce((sum, item) => sum + item.price, 0);
    },
  },
  methods: {
    drop(index) {
      this.$emit('remove', index);
    },
  },
};
</script>

<style lang="scss" scoped>
$gap: 8px;

.cart {
  padding: $gap;
  &.empty { color: gray; }
}
</style>

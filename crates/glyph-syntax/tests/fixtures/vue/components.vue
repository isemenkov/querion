<template>
  <div class="balance">
    <UserAccountBalance :hidden="hidden" @toggle="toggleBalanceVisibility" />
    <account-balance-skeleton v-if="loading"></account-balance-skeleton>
    <Divider />
    <SideLink />
    <button @click="hidden = !hidden">Toggle</button>
  </div>
</template>

<script>
import { mapGetters } from 'vuex';
import AccountBalanceSkeleton from './skeleton.vue';
import UserAccountBalance from '../user-account-balance';
import { Divider } from '@/shared/ui/divider';
import { Link as SideLink, Other } from './links';
import * as formatters from '@/shared/lib/format';

export default {
  name: 'AccountBalance',
  components: {
    UserAccountBalance,
    AccountBalanceSkeleton,
    Divider,
    'side-link': Other,
  },
  data: () => ({ hidden: false, loading: false }),
  computed: { ...mapGetters(['balance']) },
  methods: {
    toggleBalanceVisibility() {
      this.hidden = !this.hidden;
    },
  },
};
</script>

import { Column, Entity, ManyToOne, PrimaryGeneratedColumn } from "typeorm";
import type { Order } from "./Order";
import type { Product } from "./Product";

@Entity()
export class OrderLine {
  @PrimaryGeneratedColumn()
  id: number;

  @Column()
  orderId: string;

  @ManyToOne("Order", "lines")
  order: Order;

  @ManyToOne(() => Product)
  product: Product;

  @Column("int")
  quantity: number;
}
